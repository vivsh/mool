//! Validation and source-shape helpers for typed queries.

use std::any::type_name;
use std::collections::HashSet;

use crate::interfaces::Record;
use crate::placeholders::Dialect;
use crate::relations::ReferenceMeta;

use super::GENERATED_PREFIX;
use super::dialect::{self, DialectFeature};
use super::expr::{ColumnRef, ExprNode};
use super::handles::{ColumnOwner, Table};
use super::plan::{ParamSource, ParamSpec};
use super::render::SelectModel;
use super::scope::QueryScope;
use super::source::{CteBody, Source, SourceColumnRef};
use crate::QueryError;

pub(super) fn validate_table_parts(
    source: &Table,
    schema: Option<&'static str>,
    table: &'static str,
) -> Result<(), QueryError> {
    let name_matches = source.data.name.as_ref() == table;
    let schema_matches = source.data.schema.as_deref() == schema
        || (schema.is_none() && source.data.schema.is_some());
    if !name_matches || !schema_matches {
        return Err(QueryError::TableMismatch {
            expected: table_name(schema, table),
            got: table_name(source.data.schema.as_deref(), source.data.name.as_ref()),
        });
    }
    Ok(())
}

pub(super) fn table_name(schema: Option<&str>, table: &str) -> String {
    match schema {
        Some(schema) => format!("{schema}.{table}"),
        None => table.to_string(),
    }
}

pub(super) fn source_key(source: &Source) -> (&'static str, Option<&str>, &str) {
    match source {
        Source::Table(table) => (
            "table",
            table.data.schema.as_deref(),
            table.data.name.as_ref(),
        ),
        Source::Cte(cte) => ("cte", None, cte.data.name.as_ref()),
        Source::Subquery(subquery) => ("subquery", None, subquery.data.name.as_ref()),
    }
}

pub(super) fn source_label(source: &Source) -> String {
    let (_, schema, name) = source_key(source);
    table_name(schema, name)
}

pub(super) fn source_alias(source: &Source, _table_alias: &str) -> String {
    match source {
        Source::Table(table) => table.data.name.to_string(),
        Source::Cte(cte) => cte.data.name.to_string(),
        Source::Subquery(subquery) => subquery.data.name.to_string(),
    }
}

pub(super) fn source_table(source: &Source) -> Result<&Table, QueryError> {
    match source {
        Source::Table(table) => Ok(table),
        Source::Cte(cte) => Err(QueryError::BindError(format!(
            "CTE '{}' cannot be used as a mutation target",
            cte.data.name
        ))),
        Source::Subquery(subquery) => Err(QueryError::BindError(format!(
            "subquery '{}' cannot be used as a mutation target",
            subquery.data.name
        ))),
    }
}

pub(super) fn validate_source_shape<T>(source: &Source) -> Result<(), QueryError>
where
    T: Record,
{
    match source {
        Source::Table(table) => {
            let matches_model = table.data.model.as_ref().is_some_and(|model| {
                model.schema.as_deref() == T::record_table_schema()
                    && model.name.as_ref() == T::record_table_name()
            });
            if matches_model {
                Ok(())
            } else {
                validate_table_parts(table, T::record_table_schema(), T::record_table_name())
            }
        }
        Source::Cte(cte) => validate_output_columns::<T>(&cte.data.columns),
        Source::Subquery(subquery) => validate_output_columns::<T>(&subquery.data.columns),
    }
}

pub(super) fn validate_output_columns<T>(available: &[String]) -> Result<(), QueryError>
where
    T: Record,
{
    for column in output_columns(&T::record_column_names())? {
        if !available.iter().any(|available| available == &column) {
            return Err(QueryError::InvalidProjection(column));
        }
    }
    Ok(())
}

pub(super) fn output_columns(columns: &[String]) -> Result<Vec<String>, QueryError> {
    let mut output = Vec::with_capacity(columns.len());
    for column in columns {
        output.push(output_column(column)?);
    }
    Ok(output)
}

pub(super) fn output_column(column: &str) -> Result<String, QueryError> {
    if let Some((_, name)) = column.split_once('.') {
        validate_identifier(name)?;
        return Ok(name.to_string());
    }
    validate_identifier(column)?;
    Ok(column.to_string())
}

/// Checks the shared SQL subset and prevents name-based self-references.
pub(super) fn validate_recursive_branch(
    scope: &QueryScope,
    model: &SelectModel,
    name: &str,
    step: bool,
) -> Result<(), QueryError> {
    let invalid = |modifier| QueryError::InvalidModifier {
        modifier,
        terminal: "recursive CTE branch",
    };
    if !model.lateral_fields.is_empty() {
        return Err(invalid("lateral projection"));
    }
    if !scope.ctes.is_empty() {
        return Err(invalid("WITH"));
    }
    if !scope.orders.is_empty() {
        return Err(invalid("ORDER BY"));
    }
    if matches!(scope.source, Source::Subquery(_)) {
        return Err(invalid("derived FROM source"));
    }
    if step
        && (scope.distinct
            || !scope.distinct_on.is_empty()
            || !scope.groups.is_empty()
            || !scope.having.is_empty())
    {
        return Err(invalid("DISTINCT, GROUP BY, or HAVING in recursive step"));
    }
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
    if scope.lock.is_some() {
        return Err(invalid("row locking"));
    }
    let (_, root_schema, root_name) = source_key(&scope.source);
    if (!step && root_schema.is_none() && root_name.eq_ignore_ascii_case(name))
        || model.references.values().any(|reference| {
            reference.table_schema.is_none() && reference.table_name.eq_ignore_ascii_case(name)
        })
    {
        return Err(QueryError::BindError(format!(
            "recursive CTE '{name}' shadows a source used by one of its branches"
        )));
    }
    let mut columns = HashSet::new();
    for column in &model.columns {
        let name = output_column(column)?;
        if !columns.insert(name.to_ascii_lowercase()) {
            return Err(QueryError::InvalidProjection(format!(
                "duplicate recursive CTE output column '{name}'"
            )));
        }
    }
    for expr in scope.expression_nodes() {
        validate_recursive_expression(expr, step)?;
    }
    Ok(())
}

/// Checks that branch expressions can be evaluated in one portable select.
fn validate_recursive_expression(node: &ExprNode, step: bool) -> Result<(), QueryError> {
    let invalid = |modifier| QueryError::InvalidModifier {
        modifier,
        terminal: "recursive CTE branch",
    };
    let validate = |expr: &ExprNode| validate_recursive_expression(expr, step);
    match node {
        ExprNode::Column(_) | ExprNode::Value(_) => Ok(()),
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        ExprNode::Excluded(_) => Ok(()),
        ExprNode::Binary { left, right, .. } | ExprNode::Bool { left, right, .. } => {
            validate(left)?;
            validate(right)
        }
        ExprNode::Unary { expr, .. } | ExprNode::NullCheck { expr, .. } => validate(expr),
        ExprNode::Between {
            expr, lower, upper, ..
        } => {
            validate(expr)?;
            validate(lower)?;
            validate(upper)
        }
        ExprNode::Function { function, .. } if step && function.supports_window() => {
            Err(invalid("aggregate or window function in recursive step"))
        }
        ExprNode::Function { args, .. } | ExprNode::Custom { args, .. } => args
            .iter()
            .try_for_each(|expr| validate_recursive_expression(expr, step)),
        ExprNode::InList { left, values, .. } => {
            validate(left)?;
            values
                .iter()
                .try_for_each(|expr| validate_recursive_expression(expr, step))
        }
        #[cfg(feature = "text-search")]
        ExprNode::TextSearch { query, .. } => validate(query),
        #[cfg(feature = "fuzzy-search")]
        ExprNode::Fuzzy {
            query, threshold, ..
        } => {
            validate(query)?;
            threshold.as_deref().map_or(Ok(()), validate)
        }
        #[cfg(feature = "vector")]
        ExprNode::VectorDistance { query, .. } => validate(query),
        ExprNode::Over { .. } => Err(invalid("window expression")),
        ExprNode::InSource { .. }
        | ExprNode::RelationExists { .. }
        | ExprNode::RelationAggregate { .. }
        | ExprNode::ManyToManyExists { .. } => Err(invalid("subquery expression")),
    }
}

pub(super) fn validate_table_source(table: &Table, source: &Source) -> Result<(), QueryError> {
    match source {
        Source::Table(source) => validate_table_identity(table, source),
        _ => Err(QueryError::BindError(
            "table column does not belong to query source".to_string(),
        )),
    }
}

pub(super) fn validate_source_identity(
    expected: &Source,
    actual: &Source,
) -> Result<(), QueryError> {
    if expected == actual {
        return Ok(());
    }
    Err(QueryError::BindError(format!(
        "source column belongs to '{}', not '{}'",
        source_label(expected),
        source_label(actual)
    )))
}

pub(super) fn validate_table_identity(left: &Table, right: &Table) -> Result<(), QueryError> {
    if left != right {
        return Err(QueryError::BindError(format!(
            "column belongs to '{}', not '{}'",
            table_name(left.data.schema.as_deref(), left.data.name.as_ref()),
            table_name(right.data.schema.as_deref(), right.data.name.as_ref())
        )));
    }
    Ok(())
}

pub(super) fn is_model_root(reference: &str, model: &SelectModel) -> bool {
    reference == model.root_alias || reference == model.scan_root_alias
}

pub(super) fn is_logical_root(reference: &str, source: &Source, root_alias: Option<&str>) -> bool {
    if let Some(root_alias) = root_alias
        && reference == root_alias
    {
        return true;
    }
    reference == source_alias(source, source_key(source).2)
}

pub(super) fn validate_source_column(column: &SourceColumnRef) -> Result<(), QueryError> {
    validate_identifier(&column.name)?;
    if let Some(owner) = &column.owner {
        validate_picked_source(&column.source, owner)?;
    }
    match &column.source {
        Source::Cte(cte) => validate_named_output(&cte.data.columns, &column.name),
        Source::Subquery(subquery) => validate_named_output(&subquery.data.columns, &column.name),
        Source::Table(table) => {
            if let Some(columns) = &table.data.columns {
                return validate_named_output(columns, &column.name);
            }
            Ok(())
        }
    }
}

pub(super) fn validate_picked_source(expected: &Source, actual: &Source) -> Result<(), QueryError> {
    if expected == actual {
        return Ok(());
    }
    Err(QueryError::BindError(format!(
        "picked column belongs to '{}', not '{}'",
        source_label(actual),
        source_label(expected)
    )))
}

pub(super) fn validate_named_output(columns: &[String], name: &str) -> Result<(), QueryError> {
    if columns.iter().any(|column| column == name) {
        return Ok(());
    }
    Err(QueryError::InvalidProjection(name.to_string()))
}

/// Rejects recursive definitions even when nested inside a mutation's source.
pub(super) fn reject_recursive_mutation(
    source: &Source,
    dialect: Dialect,
) -> Result<(), QueryError> {
    if source_has_recursive_cte(source) {
        return Err(recursive_mutation_error(dialect));
    }
    Ok(())
}

/// Checks the mutation's registered CTEs, attached sources and filters.
pub(super) fn reject_recursive_mutation_scope(
    scope: &QueryScope,
    dialect: Dialect,
) -> Result<(), QueryError> {
    if scope_has_recursive_cte(scope) {
        return Err(recursive_mutation_error(dialect));
    }
    Ok(())
}

fn recursive_mutation_error(dialect: Dialect) -> QueryError {
    QueryError::Unsupported {
        dialect: dialect.name(),
        feature: "recursive CTEs in mutations",
    }
}

fn source_has_recursive_cte(source: &Source) -> bool {
    match source {
        Source::Cte(cte) => cte_body_is_recursive(&cte.data.body),
        Source::Subquery(query) => scope_has_recursive_cte(&query.data.scope),
        Source::Table(_) => false,
    }
}

fn cte_body_is_recursive(body: &CteBody) -> bool {
    match body {
        CteBody::Select(select) => scope_has_recursive_cte(&select.scope),
        CteBody::Recursive { .. } | CteBody::SelfReference => true,
    }
}

fn scope_has_recursive_cte(scope: &QueryScope) -> bool {
    scope
        .ctes
        .iter()
        .any(|cte| cte_body_is_recursive(&cte.data.body))
        || source_has_recursive_cte(&scope.source)
        || scope.mutation_sources.iter().any(source_has_recursive_cte)
        || scope.expression_nodes().any(expr_has_recursive_cte)
}

/// Recurses through expression children that may use a derived source.
fn expr_has_recursive_cte(node: &ExprNode) -> bool {
    match node {
        ExprNode::Column(_) | ExprNode::Value(_) => false,
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        ExprNode::Excluded(_) => false,
        ExprNode::Binary { left, right, .. } | ExprNode::Bool { left, right, .. } => {
            expr_has_recursive_cte(left) || expr_has_recursive_cte(right)
        }
        ExprNode::Unary { expr, .. } | ExprNode::NullCheck { expr, .. } => {
            expr_has_recursive_cte(expr)
        }
        ExprNode::Between {
            expr, lower, upper, ..
        } => {
            expr_has_recursive_cte(expr)
                || expr_has_recursive_cte(lower)
                || expr_has_recursive_cte(upper)
        }
        ExprNode::Function { args, .. } | ExprNode::Custom { args, .. } => {
            args.iter().any(expr_has_recursive_cte)
        }
        ExprNode::InSource { left, source } => {
            expr_has_recursive_cte(left) || source_has_recursive_cte(&source.source)
        }
        ExprNode::InList { left, values, .. } => {
            expr_has_recursive_cte(left) || values.iter().any(expr_has_recursive_cte)
        }
        ExprNode::RelationExists { predicate, .. }
        | ExprNode::ManyToManyExists { predicate, .. } => {
            predicate.as_deref().is_some_and(expr_has_recursive_cte)
        }
        ExprNode::RelationAggregate { expr, .. } => {
            expr.as_deref().is_some_and(expr_has_recursive_cte)
        }
        ExprNode::Over { expr, window } => {
            expr_has_recursive_cte(expr)
                || window.partitions.iter().any(expr_has_recursive_cte)
                || window
                    .orders
                    .iter()
                    .any(|order| expr_has_recursive_cte(&order.expr))
                || window.frame.as_ref().is_some_and(|frame| {
                    [&frame.start, &frame.end]
                        .iter()
                        .any(|bound| bound.expr.as_deref().is_some_and(expr_has_recursive_cte))
                })
        }
        #[cfg(feature = "text-search")]
        ExprNode::TextSearch { query, .. } => expr_has_recursive_cte(query),
        #[cfg(feature = "fuzzy-search")]
        ExprNode::Fuzzy {
            query, threshold, ..
        } => {
            expr_has_recursive_cte(query)
                || threshold.as_deref().is_some_and(expr_has_recursive_cte)
        }
        #[cfg(feature = "vector")]
        ExprNode::VectorDistance { query, .. } => expr_has_recursive_cte(query),
    }
}

pub(super) fn validate_expr_owners(
    node: &ExprNode,
    source: &Source,
    references: Option<&HashSet<&str>>,
    root_alias: Option<&str>,
    allow_references: bool,
) -> Result<(), QueryError> {
    check_owners(
        node,
        source,
        references,
        root_alias,
        allow_references,
        false,
    )
}

/// A conflict predicate has one physical target and its proposed row.
pub(super) fn validate_guard_owners(node: &ExprNode, source: &Source) -> Result<(), QueryError> {
    check_owners(node, source, None, None, false, true)
}

fn check_owners(
    node: &ExprNode,
    source: &Source,
    references: Option<&HashSet<&str>>,
    root_alias: Option<&str>,
    allow_references: bool,
    conflict: bool,
) -> Result<(), QueryError> {
    let visit = |node: &ExprNode| {
        check_owners(
            node,
            source,
            references,
            root_alias,
            allow_references,
            conflict,
        )
    };
    let column_owner = |column: &ColumnRef| {
        if conflict {
            validate_conflict_columns(std::slice::from_ref(column), source_table(source)?)
        } else {
            validate_column_owner(column, source, references, root_alias, allow_references)
        }
    };
    match node {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        ExprNode::Excluded(column) if conflict => column_owner(column),
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        ExprNode::Excluded(_) => Err(QueryError::BindError(
            "EXCLUDED is only available in an update_if predicate".into(),
        )),
        ExprNode::Column(column) => column_owner(column),
        ExprNode::Value(_) => Ok(()),
        ExprNode::Binary { left, right, .. } | ExprNode::Bool { left, right, .. } => {
            visit(left)?;
            visit(right)
        }
        ExprNode::Unary { expr, .. } | ExprNode::NullCheck { expr, .. } => visit(expr),
        ExprNode::Between {
            expr, lower, upper, ..
        } => {
            visit(expr)?;
            visit(lower)?;
            visit(upper)
        }
        ExprNode::Function { args, .. } | ExprNode::Custom { args, .. } => {
            for arg in args {
                visit(arg)?;
            }
            Ok(())
        }
        #[cfg(feature = "text-search")]
        ExprNode::TextSearch { table, query, .. } => {
            validate_table_source(table, source)?;
            visit(query)
        }
        #[cfg(feature = "fuzzy-search")]
        ExprNode::Fuzzy {
            column,
            query,
            threshold,
            ..
        } => {
            column_owner(column)?;
            visit(query)?;
            if let Some(threshold) = threshold {
                visit(threshold)?;
            }
            Ok(())
        }
        #[cfg(feature = "vector")]
        ExprNode::VectorDistance { column, query, .. } => {
            column_owner(column)?;
            visit(query)
        }
        ExprNode::Over { expr, window } => {
            visit(expr)?;
            validate_window_owners(window, source, references, root_alias, allow_references)
        }
        ExprNode::InSource { left, source: rhs } => {
            visit(left)?;
            if let Source::Subquery(query) = &rhs.source {
                query.data.scope.validate_scope_errors()?;
            }
            validate_source_column(rhs)
        }
        ExprNode::InList { left, values, .. } => {
            visit(left)?;
            for value in values {
                visit(value)?;
            }
            Ok(())
        }
        ExprNode::RelationExists { .. } => Ok(()),
        ExprNode::RelationAggregate { .. } => Ok(()),
        ExprNode::ManyToManyExists { .. } => Ok(()),
    }
}

pub(super) fn contains_window(node: &ExprNode) -> bool {
    match node {
        ExprNode::Over { .. } => true,
        ExprNode::Binary { left, right, .. } | ExprNode::Bool { left, right, .. } => {
            contains_window(left) || contains_window(right)
        }
        ExprNode::Unary { expr, .. } | ExprNode::NullCheck { expr, .. } => contains_window(expr),
        ExprNode::Between {
            expr, lower, upper, ..
        } => contains_window(expr) || contains_window(lower) || contains_window(upper),
        ExprNode::Function { args, .. } | ExprNode::Custom { args, .. } => {
            args.iter().any(contains_window)
        }
        #[cfg(feature = "text-search")]
        ExprNode::TextSearch { query, .. } => contains_window(query),
        #[cfg(feature = "fuzzy-search")]
        ExprNode::Fuzzy {
            query, threshold, ..
        } => contains_window(query) || threshold.as_deref().is_some_and(contains_window),
        #[cfg(feature = "vector")]
        ExprNode::VectorDistance { query, .. } => contains_window(query),
        ExprNode::InSource { left, source } => {
            contains_window(left) || source_contains_window(&source.source)
        }
        ExprNode::InList { left, values, .. } => {
            contains_window(left) || values.iter().any(contains_window)
        }
        ExprNode::RelationExists { predicate, .. } => match predicate {
            Some(predicate) => contains_window(predicate),
            None => false,
        },
        ExprNode::RelationAggregate { expr, .. } => match expr {
            Some(expr) => contains_window(expr),
            None => false,
        },
        ExprNode::ManyToManyExists { predicate, .. } => match predicate {
            Some(predicate) => contains_window(predicate),
            None => false,
        },
        ExprNode::Column(_) | ExprNode::Value(_) => false,
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        ExprNode::Excluded(_) => false,
    }
}

fn validate_column_owner(
    column: &ColumnRef,
    source: &Source,
    references: Option<&HashSet<&str>>,
    root_alias: Option<&str>,
    allow_references: bool,
) -> Result<(), QueryError> {
    match &column.owner {
        // The matching lexical binding is checked during rendering; a subquery is
        // constructed before its provider context exists.
        ColumnOwner::OuterRoot(_) if allow_references => Ok(()),
        ColumnOwner::OuterRoot(_) => Err(QueryError::InvalidProjection(
            "outer column outside lateral provider".into(),
        )),
        ColumnOwner::Root(table) => validate_table_source(table, source),
        ColumnOwner::Source(owner) => validate_source_identity(owner, source),
        ColumnOwner::Reference(reference) if allow_references => {
            let Some(references) = references else {
                return Err(QueryError::UnknownAlias(reference.to_string()));
            };
            if is_logical_root(reference, source, root_alias)
                || references.contains(reference.as_ref())
            {
                Ok(())
            } else {
                Err(QueryError::UnknownAlias(reference.to_string()))
            }
        }
        ColumnOwner::Reference(reference) => Err(QueryError::BindError(format!(
            "mutation filters do not support reference column '{reference}'"
        ))),
    }
}

pub(super) fn reject_window(node: &ExprNode, clause: &str) -> Result<(), QueryError> {
    if contains_window(node) {
        return Err(QueryError::BindError(format!(
            "window functions are not allowed in {clause}"
        )));
    }
    Ok(())
}

fn validate_window_owners(
    window: &super::window::WindowSpec,
    source: &Source,
    references: Option<&HashSet<&str>>,
    root_alias: Option<&str>,
    allow_references: bool,
) -> Result<(), QueryError> {
    for expr in &window.partitions {
        validate_expr_owners(expr, source, references, root_alias, allow_references)?;
    }
    for order in &window.orders {
        validate_expr_owners(
            &order.expr,
            source,
            references,
            root_alias,
            allow_references,
        )?;
    }
    if let Some(frame) = &window.frame {
        validate_bound_owners(
            &frame.start,
            source,
            references,
            root_alias,
            allow_references,
        )?;
        validate_bound_owners(&frame.end, source, references, root_alias, allow_references)?;
    }
    Ok(())
}

fn validate_bound_owners(
    bound: &super::window::FrameBound,
    source: &Source,
    references: Option<&HashSet<&str>>,
    root_alias: Option<&str>,
    allow_references: bool,
) -> Result<(), QueryError> {
    if let Some(expr) = &bound.expr {
        validate_expr_owners(expr, source, references, root_alias, allow_references)?;
    }
    Ok(())
}

fn source_contains_window(source: &super::source::Source) -> bool {
    match source {
        super::source::Source::Subquery(subquery) => subquery
            .data
            .scope
            .output_assignments
            .iter()
            .any(|assignment| contains_window(&assignment.expr)),
        super::source::Source::Table(_) | super::source::Source::Cte(_) => false,
    }
}

pub(super) fn validate_conflict_columns(
    columns: &[ColumnRef],
    source: &Table,
) -> Result<(), QueryError> {
    for column in columns {
        validate_identifier(&column.name)?;
        match &column.owner {
            ColumnOwner::OuterRoot(_) => {
                return Err(QueryError::InvalidProjection(
                    "outer column in conflict target".into(),
                ));
            }
            ColumnOwner::Root(table) => validate_table_identity(table, source)?,
            ColumnOwner::Source(owner) => {
                return Err(QueryError::BindError(format!(
                    "upsert conflict column cannot use source '{}'",
                    source_label(owner)
                )));
            }
            ColumnOwner::Reference(reference) => {
                return Err(QueryError::BindError(format!(
                    "upsert conflict column cannot use reference '{}'",
                    reference
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_returning_supported(dialect: Dialect) -> Result<(), QueryError> {
    dialect::validate_feature(dialect, DialectFeature::Returning)
}

pub(super) fn validate_returning_projection(model: &SelectModel) -> Result<(), QueryError> {
    if !model.lateral_fields.is_empty() {
        return Err(QueryError::InvalidProjection(
            "lateral projections are read-only".into(),
        ));
    }
    if let Some(reference) = model.references.keys().next() {
        return Err(QueryError::BindError(format!(
            "RETURNING does not support joined reference '{}'",
            reference
        )));
    }
    for column in &model.columns {
        output_column(column)?;
    }
    Ok(())
}

pub(super) fn validate_reference(reference: &ReferenceMeta) -> Result<(), QueryError> {
    validate_identifier(reference.logical_name)?;
    validate_identifier(reference.table_name)?;
    if reference.columns.is_empty() {
        return Err(QueryError::MissingReference {
            reference: reference.logical_name,
            field: "on",
        });
    }
    for column in reference.columns {
        validate_identifier(column.to)?;
        if column.from.is_empty() {
            return Err(QueryError::MissingReference {
                reference: reference.logical_name,
                field: "from",
            });
        }
    }
    Ok(())
}

pub(super) fn validate_param_compatible(
    name: &str,
    existing: &ParamSpec,
    rust_type: Option<&'static str>,
    source: ParamSource,
) -> Result<(), QueryError> {
    if existing.rust_type != rust_type || existing.source != source {
        return Err(QueryError::BindError(format!(
            "conflicting parameter '{}'",
            name
        )));
    }
    Ok(())
}

pub(super) fn validate_var_name(name: &str) -> Result<(), QueryError> {
    validate_identifier(name)?;
    if name.starts_with(GENERATED_PREFIX) || name.starts_with("__var_") {
        return Err(QueryError::InvalidIdentifier(name.to_string()));
    }
    Ok(())
}

pub(crate) fn validate_identifier(value: &str) -> Result<(), QueryError> {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err(QueryError::InvalidIdentifier(value.to_string()));
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(QueryError::InvalidIdentifier(value.to_string()));
    }
    Ok(())
}

pub(super) fn generated_source_name<T>(prefix: &str) -> String {
    let raw = type_name::<T>().rsplit("::").next().unwrap_or("row");
    let ident = to_identifier(raw);
    format!("{prefix}_{ident}")
}

pub(super) fn to_identifier(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    if out.is_empty() || out.starts_with(|ch: char| ch.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}
