//! Native lateral sources and their private ordered scan layout.
use super::super::handles::{Reference, VarId};
use super::super::lateral::LateralField;
use super::super::scope::QueryScope;
use super::super::source::Source;
use super::super::validate::validate_identifier;
use super::{RenderMode, Renderer, SelectModel};
use crate::placeholders::Dialect;
use crate::{JoinType, QueryError};

impl Renderer {
    /// Binds the provider once and renders its SELECT with a lexical outer owner.
    pub(super) fn render_lateral(
        &mut self,
        parent: &SelectModel,
        field: &LateralField,
        sql: &mut String,
    ) -> Result<(), QueryError> {
        if !matches!(self.dialect(), Dialect::Postgres | Dialect::Mysql) {
            return Err(QueryError::Unsupported {
                dialect: self.dialect().name(),
                feature: "lateral projections",
            });
        }
        validate_identifier(field.name)?;
        if field.name.eq_ignore_ascii_case(&parent.root_alias)
            || parent
                .references
                .keys()
                .any(|a| a.eq_ignore_ascii_case(field.name))
        {
            return Err(QueryError::InvalidProjection(format!(
                "colliding lateral alias '{}'",
                field.name
            )));
        }
        let Source::Table(table) = &parent.source else {
            return Err(QueryError::InvalidProjection(
                "lateral requires a physical model root".into(),
            ));
        };
        let id = VarId::next();
        let binding = Reference {
            name: field.name.into(),
            outer: Some(id),
        };
        let body = (field.build)(table, &binding)?;
        let mut model = body.data.model.clone();
        if model
            .references
            .keys()
            .any(|a| a.eq_ignore_ascii_case(&parent.root_alias))
        {
            return Err(QueryError::InvalidProjection(
                "provider reference shadows its outer root".into(),
            ));
        }
        let mut index = 0;
        while model.root_alias.eq_ignore_ascii_case(&parent.root_alias)
            || model.references.contains_key(&model.root_alias)
        {
            model.root_alias = format!("__mool_inner_{index}");
            index += 1;
        }
        let optional = field.join == JoinType::Left;
        model.outer = Some((id, parent.root_alias.clone(), optional));
        sql.push_str(if optional {
            " LEFT JOIN LATERAL ("
        } else {
            " INNER JOIN LATERAL ("
        });
        sql.push_str(&self.render_select(&body.data.scope, &model, body.data.slice)?);
        sql.push_str(") AS ");
        sql.push_str(field.name);
        sql.push_str(" ON TRUE");
        let mut binds = std::collections::HashMap::new();
        body.data.scope.collect_binds_into(&mut binds)?;
        for (id, value) in binds {
            let param = self
                .var_names
                .get(&id)
                .and_then(|name| self.params.get_mut(name))
                .ok_or_else(|| QueryError::BindError("unused lateral provider binding".into()))?;
            if param.value.replace(value).is_some() {
                return Err(QueryError::BindError(
                    "duplicate lateral provider binding".into(),
                ));
            }
        }
        Ok(())
    }

    /// Emits hidden presence slots and stable output names without changing record metadata.
    pub(super) fn render_lateral_projection(
        &mut self,
        scope: &QueryScope,
        model: &SelectModel,
        sql: &mut String,
    ) -> Result<(), QueryError> {
        let materialized = model.reads_lateral_slots();
        let mut names = std::collections::HashSet::new();
        let mut offsets = std::collections::HashMap::new();
        for (index, column) in model.columns.iter().enumerate() {
            if index != 0 {
                sql.push_str(", ");
            }
            let wire = model.wire_name(index);
            if !names.insert(wire.to_ascii_lowercase()) {
                return Err(QueryError::InvalidProjection(format!(
                    "duplicate lateral output '{wire}'"
                )));
            }
            let field = column
                .split_once('.')
                .and_then(|(owner, _)| model.lateral_fields.iter().find(|f| f.name == owner));
            let mut value = None;
            if let Some(field) = field {
                let n = offsets.entry(field.name).or_insert(0usize);
                if *n == 0 && field.join == JoinType::Left {
                    let marker = format!("__mool_present_{index}");
                    if !names.insert(marker.clone()) {
                        return Err(QueryError::InvalidProjection(marker));
                    }
                    let origin = if materialized {
                        format!("{}.{marker}", model.root_alias)
                    } else {
                        format!("{}.__mool_present", field.name)
                    };
                    sql.push_str(&format!("{origin} AS {marker}, "));
                }
                value = Some(format!("{}.__mool_col_{}", field.name, *n));
                *n += 1;
            }
            if let Some(a) = scope
                .output_assignments
                .iter()
                .find(|a| a.target.name.as_ref() == column)
            {
                sql.push_str(&self.render_expr(&a.expr, RenderMode::Select(model))?);
            } else if materialized {
                sql.push_str(&format!("{}.{wire}", model.root_alias));
            } else if let Some(value) = value {
                sql.push_str(&value);
            } else {
                sql.push_str(&self.resolve_model_column(column, model)?);
            }
            sql.push_str(" AS ");
            sql.push_str(&wire);
        }
        Ok(())
    }
}
