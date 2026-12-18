//! SQL expression rendering.

use std::collections::HashMap;
use std::sync::Arc;

use super::super::dialect::DialectFeature;
use super::super::expr::{ColumnRef, ExprNode};
use super::super::extension::CustomExpressionSpec;
use super::super::extension::ExprRenderCtx;
use super::super::handles::{ColumnOwner, Table};
use super::super::source::Source;
use super::super::validate::validate_conflict_columns;
use super::super::validate::{
    is_model_root, reject_recursive_mutation, source_alias, source_table, validate_identifier,
    validate_reference, validate_source_identity, validate_table_source,
};
use super::{RenderMode, Renderer, SelectModel};
use crate::QueryError;

struct ManyToManyExists<'a> {
    from_through: &'a crate::ReferenceMeta,
    through_to: &'a crate::ReferenceMeta,
    through: &'a Table,
    target: &'a Table,
    predicate: Option<&'a ExprNode>,
    negated: bool,
}

#[derive(Clone)]
struct CachedPostgresArg {
    sql: String,
    occurrences: Vec<(String, usize)>,
}

impl Renderer {
    pub(in crate::queries) fn render_expr(
        &mut self,
        node: &ExprNode,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        match node {
            ExprNode::Column(column) => self.render_column(column, mode),
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            ExprNode::Excluded(column) => {
                let RenderMode::ConflictUpdate(table) = mode else {
                    return Err(QueryError::BindError(
                        "EXCLUDED is only available in an update_if predicate".into(),
                    ));
                };
                validate_conflict_columns(std::slice::from_ref(column), table)?;
                Ok(format!("EXCLUDED.{}", column.name))
            }
            ExprNode::Value(value) => self.render_value(value),
            ExprNode::Binary { left, op, right } => self.render_binary(left, op, right, mode),
            ExprNode::Unary { op, expr } => Ok(format!("{op} ({})", self.render_expr(expr, mode)?)),
            ExprNode::NullCheck { expr, negated } => Ok(format!(
                "({} IS {}NULL)",
                self.render_expr(expr, mode)?,
                if *negated { "NOT " } else { "" }
            )),
            ExprNode::Between {
                expr,
                lower,
                upper,
                negated,
            } => Ok(format!(
                "({} {}BETWEEN {} AND {})",
                self.render_expr(expr, mode)?,
                if *negated { "NOT " } else { "" },
                self.render_expr(lower, mode)?,
                self.render_expr(upper, mode)?
            )),
            ExprNode::Bool { left, op, right } => Ok(format!(
                "({} {} {})",
                self.render_expr(left, mode)?,
                op,
                self.render_expr(right, mode)?
            )),
            ExprNode::Function {
                function,
                args,
                args_syntax,
            } => {
                function.validate(self.dialect, args.len())?;
                let name = function.name(self.dialect)?;
                let rendered = match args_syntax {
                    super::super::expr::FunctionArgSyntax::Expressions => args
                        .iter()
                        .map(|arg| self.render_expr(arg, mode))
                        .collect::<Result<Vec<_>, _>>()?
                        .join(", "),
                    super::super::expr::FunctionArgSyntax::Star => "*".to_string(),
                };
                Ok(format!("{name}({rendered})"))
            }
            ExprNode::Custom { expression, args } => {
                self.render_custom_expression(expression, args, mode)
            }
            #[cfg(feature = "text-search")]
            ExprNode::TextSearch {
                table,
                name,
                query,
                result,
                mode: query_mode,
            } => self.render_text_search(table, name, query, *result, *query_mode, mode),
            #[cfg(feature = "fuzzy-search")]
            ExprNode::Fuzzy {
                column,
                query,
                operation,
                threshold,
            } => self.render_fuzzy(column, query, *operation, threshold.as_deref(), mode),
            #[cfg(feature = "vector")]
            ExprNode::VectorDistance {
                column,
                query,
                operation,
            } => self.render_vector_distance(column, query, *operation, mode),
            ExprNode::Over { expr, window } => {
                super::super::render_window::render_over(self, expr, window, mode)
            }
            ExprNode::InSource { left, source } => {
                if !matches!(mode, RenderMode::Select(_)) {
                    reject_recursive_mutation(&source.source, self.dialect())?;
                }
                Ok(format!(
                    "{} IN ({})",
                    self.render_expr(left, mode)?,
                    self.render_source_column_query(source)?
                ))
            }
            ExprNode::InList {
                left,
                values,
                negated,
            } => {
                if values.is_empty() {
                    return Ok(if *negated { "TRUE" } else { "FALSE" }.to_string());
                }
                let rendered = values
                    .iter()
                    .map(|value| self.render_expr(value, mode))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(format!(
                    "{} {}IN ({})",
                    self.render_expr(left, mode)?,
                    if *negated { "NOT " } else { "" },
                    rendered.join(", ")
                ))
            }
            ExprNode::RelationExists {
                reference,
                target,
                predicate,
                negated,
            } => {
                self.render_relation_exists(reference, target, predicate.as_deref(), *negated, mode)
            }
            ExprNode::RelationAggregate {
                function,
                reference,
                target,
                expr,
            } => self.render_relation_aggregate(function, reference, target, expr.as_deref(), mode),
            ExprNode::ManyToManyExists {
                from_through,
                through_to,
                through,
                target,
                predicate,
                negated,
            } => self.render_many_to_many_exists(
                ManyToManyExists {
                    from_through,
                    through_to,
                    through,
                    target,
                    predicate: predicate.as_deref(),
                    negated: *negated,
                },
                mode,
            ),
        }
    }

    /// Renders a custom expression while preserving per-dialect child reuse semantics.
    fn render_custom_expression(
        &mut self,
        expression: &Arc<dyn CustomExpressionSpec>,
        args: &[ExprNode],
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        expression.validate(self.dialect)?;
        let dialect = self.dialect;
        let mut cache = vec![None; args.len()];
        let mut render_arg = |index: usize, sql: &mut String| {
            self.render_custom_arg(args, index, mode, &mut cache, sql)
        };
        let mut ctx = ExprRenderCtx::new(dialect, &mut render_arg);
        expression.render(&mut ctx)?;
        Ok(ctx.finish())
    }

    /// Renders one custom child, caching PostgreSQL SQL and logical parameters by index.
    fn render_custom_arg(
        &mut self,
        args: &[ExprNode],
        index: usize,
        mode: RenderMode<'_>,
        cache: &mut [Option<CachedPostgresArg>],
        sql: &mut String,
    ) -> Result<(), QueryError> {
        let arg = args
            .get(index)
            .ok_or_else(|| QueryError::BindError(format!("missing expression argument {index}")))?;
        if self.dialect != crate::SqlDialect::Postgres {
            sql.push_str(&self.render_expr(arg, mode)?);
            return Ok(());
        }
        if let Some(cached) = cache.get(index).and_then(Clone::clone) {
            self.repeat_postgres_occurrences(&cached.occurrences)?;
            sql.push_str(&cached.sql);
            return Ok(());
        }
        let before = self.param_occurrence_counts();
        let rendered = self.render_expr(arg, mode)?;
        let cached = CachedPostgresArg {
            sql: rendered.clone(),
            occurrences: self.param_occurrence_delta(&before),
        };
        cache[index] = Some(cached);
        sql.push_str(&rendered);
        Ok(())
    }

    fn param_occurrence_counts(&self) -> HashMap<String, usize> {
        self.params
            .iter()
            .map(|(name, param)| (name.clone(), param.spec.occurrences.len()))
            .collect()
    }

    fn param_occurrence_delta(&self, before: &HashMap<String, usize>) -> Vec<(String, usize)> {
        self.params
            .iter()
            .filter_map(|(name, param)| {
                let added = param
                    .spec
                    .occurrences
                    .len()
                    .saturating_sub(before.get(name).copied().unwrap_or(0));
                (added > 0).then(|| (name.clone(), added))
            })
            .collect()
    }

    fn repeat_postgres_occurrences(
        &mut self,
        occurrences: &[(String, usize)],
    ) -> Result<(), QueryError> {
        for (name, count) in occurrences {
            let param = self.params.get_mut(name).ok_or_else(|| {
                QueryError::BindError(format!("missing cached parameter '{name}'"))
            })?;
            param
                .spec
                .occurrences
                .extend(std::iter::repeat_n(param.spec.position, *count));
        }
        Ok(())
    }

    fn render_relation_exists(
        &mut self,
        reference: &crate::ReferenceMeta,
        target: &Table,
        predicate: Option<&ExprNode>,
        negated: bool,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        let RenderMode::Select(parent) = mode else {
            return Err(QueryError::BindError(
                "relation predicates are only supported in read queries".to_string(),
            ));
        };
        validate_reference(reference)?;
        let alias = reference.logical_name;
        validate_identifier(alias)?;
        let mut sql = String::new();
        if negated {
            sql.push_str("NOT ");
        }
        sql.push_str("EXISTS (SELECT 1 FROM ");
        sql.push_str(&self.render_table_name(target)?);
        sql.push(' ');
        sql.push_str(alias);
        sql.push_str(" WHERE ");
        self.render_relation_on(reference, RenderMode::Select(parent), alias, &mut sql)?;
        if let Some(predicate) = predicate {
            let child = relation_child_model(target, alias)?;
            sql.push_str(" AND ");
            sql.push_str(&self.render_expr(predicate, RenderMode::Select(&child))?);
        }
        sql.push(')');
        Ok(sql)
    }

    fn render_many_to_many_exists(
        &mut self,
        exists: ManyToManyExists<'_>,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        let ManyToManyExists {
            from_through,
            through_to,
            through,
            target,
            predicate,
            negated,
        } = exists;
        validate_reference(from_through)?;
        validate_reference(through_to)?;
        let through_alias = from_through.logical_name;
        let target_alias = through_to.logical_name;
        let mut sql =
            many_to_many_head(self, through, target, through_alias, target_alias, negated)?;
        self.render_through_join(through_to, through_alias, target_alias, &mut sql);
        sql.push_str(" WHERE ");
        self.render_relation_on(from_through, mode, through_alias, &mut sql)?;
        if let Some(predicate) = predicate {
            let child = relation_child_model(target, target_alias)?;
            sql.push_str(" AND ");
            sql.push_str(&self.render_expr(predicate, RenderMode::Select(&child))?);
        }
        sql.push(')');
        Ok(sql)
    }

    fn render_through_join(
        &self,
        reference: &crate::ReferenceMeta,
        through_alias: &str,
        target_alias: &str,
        sql: &mut String,
    ) {
        for (idx, column) in reference.columns.iter().enumerate() {
            if idx > 0 {
                sql.push_str(" AND ");
            }
            sql.push_str(target_alias);
            sql.push('.');
            sql.push_str(column.to);
            sql.push_str(" = ");
            sql.push_str(through_alias);
            sql.push('.');
            sql.push_str(column.from);
        }
    }

    fn render_relation_aggregate(
        &mut self,
        function: &str,
        reference: &crate::ReferenceMeta,
        target: &Table,
        expr: Option<&ExprNode>,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        let RenderMode::Select(parent) = mode else {
            return Err(QueryError::BindError(
                "relation aggregates are only supported in read queries".to_string(),
            ));
        };
        validate_reference(reference)?;
        let alias = reference.logical_name;
        validate_identifier(alias)?;
        let child = relation_child_model(target, alias)?;
        let rendered = match expr {
            Some(expr) => self.render_expr(expr, RenderMode::Select(&child))?,
            None => "*".to_string(),
        };
        let mut sql = format!(
            "(SELECT {function}({rendered}) FROM {} {} WHERE ",
            self.render_table_name(target)?,
            alias
        );
        self.render_relation_on(reference, RenderMode::Select(parent), alias, &mut sql)?;
        sql.push(')');
        Ok(sql)
    }

    fn render_relation_on(
        &self,
        reference: &crate::ReferenceMeta,
        parent: RenderMode<'_>,
        alias: &str,
        sql: &mut String,
    ) -> Result<(), QueryError> {
        for (idx, column) in reference.columns.iter().enumerate() {
            if idx > 0 {
                sql.push_str(" AND ");
            }
            sql.push_str(alias);
            sql.push('.');
            sql.push_str(column.to);
            sql.push_str(" = ");
            sql.push_str(&self.render_relation_parent_column(column.from, parent)?);
        }
        Ok(())
    }

    /// Renders a validated parent relation column for read or mutation correlation.
    fn render_relation_parent_column(
        &self,
        column: &str,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        match mode {
            RenderMode::Select(model) => self.resolve_model_column(column, model),
            RenderMode::ConflictUpdate(_) => Err(QueryError::BindError(
                "relation correlation is unavailable in an update_if predicate".into(),
            )),
            RenderMode::MutationRoot { source, .. } => {
                let table = source_table(source)?;
                let root = table.data.name.as_ref();
                validate_identifier(root)?;
                let name = match column.split_once('.') {
                    Some((owner, name)) => {
                        validate_identifier(owner)?;
                        if owner != root {
                            return Err(QueryError::UnknownAlias(owner.to_owned()));
                        }
                        name
                    }
                    None => column,
                };
                validate_identifier(name)?;
                Ok(format!("{root}.{name}"))
            }
        }
    }

    fn render_binary(
        &mut self,
        left: &ExprNode,
        op: &str,
        right: &ExprNode,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        self.validate_operator(op)?;
        Ok(format!(
            "({} {} {})",
            self.render_expr(left, mode)?,
            op,
            self.render_expr(right, mode)?
        ))
    }

    fn render_column(
        &self,
        column: &ColumnRef,
        mode: RenderMode<'_>,
    ) -> Result<String, QueryError> {
        validate_identifier(&column.name)?;
        match (mode, &column.owner) {
            (RenderMode::ConflictUpdate(table), _) => {
                validate_conflict_columns(std::slice::from_ref(column), table)?;
                Ok(format!(
                    "{}.{}",
                    super::write::conflict_target_name(table),
                    column.name
                ))
            }
            (RenderMode::Select(model), ColumnOwner::OuterRoot(id)) => {
                let (_, alias, _) = model
                    .outer
                    .as_ref()
                    .filter(|(scope, _, _)| scope == id)
                    .ok_or_else(|| {
                        QueryError::InvalidProjection(
                            "outer column outside its lateral provider".into(),
                        )
                    })?;
                Ok(format!("{alias}.{}", column.name))
            }
            (RenderMode::MutationRoot { .. }, ColumnOwner::OuterRoot(_)) => Err(
                QueryError::InvalidProjection("outer column in mutation".into()),
            ),
            (RenderMode::Select(model), ColumnOwner::Root(table)) => {
                validate_table_source(table, &model.source)?;
                Ok(format!("{}.{}", model.root_alias, column.name))
            }
            (RenderMode::Select(model), ColumnOwner::Source(source)) => {
                validate_source_identity(source, &model.source)?;
                Ok(format!("{}.{}", model.root_alias, column.name))
            }
            (RenderMode::Select(model), ColumnOwner::Reference(reference)) => {
                if is_model_root(reference, model) {
                    return Ok(format!("{}.{}", model.root_alias, column.name));
                }
                if !model.references.contains_key(reference.as_ref()) {
                    return Err(QueryError::UnknownAlias(reference.to_string()));
                }
                Ok(format!("{reference}.{}", column.name))
            }
            (RenderMode::MutationRoot { source, sources }, ColumnOwner::Root(table)) => {
                self.render_mutation_table_column(table, &column.name, source, sources)
            }
            (RenderMode::MutationRoot { source, sources }, ColumnOwner::Source(owner)) => {
                self.render_mutation_source_column(owner, &column.name, source, sources)
            }
            (RenderMode::MutationRoot { .. }, ColumnOwner::Reference(reference)) => {
                Err(QueryError::BindError(format!(
                    "mutation filters do not support reference column '{}'",
                    reference
                )))
            }
        }
    }

    fn render_mutation_table_column(
        &self,
        table: &super::super::handles::Table,
        column: &str,
        target: &super::super::source::Source,
        sources: &[super::super::source::Source],
    ) -> Result<String, QueryError> {
        if validate_table_source(table, target).is_ok() {
            if sources.is_empty() {
                return Ok(column.to_string());
            }
            return Ok(format!("{}.{}", table.data.name, column));
        }
        let owner = super::super::source::Source::Table(table.clone());
        self.render_attached_mutation_column(&owner, column, sources)
    }

    fn render_mutation_source_column(
        &self,
        owner: &super::super::source::Source,
        column: &str,
        target: &super::super::source::Source,
        sources: &[super::super::source::Source],
    ) -> Result<String, QueryError> {
        if validate_source_identity(owner, target).is_ok() {
            return Ok(column.to_string());
        }
        self.render_attached_mutation_column(owner, column, sources)
    }

    fn render_attached_mutation_column(
        &self,
        owner: &super::super::source::Source,
        column: &str,
        sources: &[super::super::source::Source],
    ) -> Result<String, QueryError> {
        let Some(index) = sources.iter().position(|source| source == owner) else {
            return Err(QueryError::MutationSourceNotAttached {
                label: super::super::validate::source_label(owner),
            });
        };
        Ok(format!(
            "{}.{}",
            super::mutation_source_alias(index),
            column
        ))
    }

    fn validate_operator(&self, op: &str) -> Result<(), QueryError> {
        if op == "ILIKE" {
            self.dialect_renderer
                .validate_feature(DialectFeature::Ilike)?;
        }
        Ok(())
    }
}

fn relation_child_model(target: &Table, alias: &str) -> Result<SelectModel, QueryError> {
    validate_identifier(alias)?;
    Ok(SelectModel {
        source: Source::Table(target.clone()),
        root_alias: alias.to_string(),
        scan_root_alias: source_alias(&Source::Table(target.clone()), alias),
        references: indexmap::IndexMap::new(),
        lateral_fields: Vec::new(),
        outer: None,
        columns: Vec::new(),
        result_type: "",
    })
}

fn many_to_many_head(
    renderer: &Renderer,
    through: &Table,
    target: &Table,
    through_alias: &str,
    target_alias: &str,
    negated: bool,
) -> Result<String, QueryError> {
    validate_identifier(through_alias)?;
    validate_identifier(target_alias)?;
    let mut sql = String::new();
    if negated {
        sql.push_str("NOT ");
    }
    sql.push_str("EXISTS (SELECT 1 FROM ");
    sql.push_str(&renderer.render_table_name(through)?);
    sql.push(' ');
    sql.push_str(through_alias);
    sql.push_str(" JOIN ");
    sql.push_str(&renderer.render_table_name(target)?);
    sql.push(' ');
    sql.push_str(target_alias);
    sql.push_str(" ON ");
    Ok(sql)
}
