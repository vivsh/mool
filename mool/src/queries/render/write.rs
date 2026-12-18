//! Write-value and upsert rendering.

use super::super::binds::upsert_update_columns;
use super::super::dialect::DialectFeature;
use super::super::expr::ColumnRef;
use super::super::scope::QueryScope;
use super::super::values::WriteSlot;
use super::{RenderMode, Renderer};
use crate::QueryError;

/// Avoids shadowing the backend's `EXCLUDED` pseudo-table.
pub(super) fn conflict_target_name(table: &super::super::handles::Table) -> &str {
    if table.data.name.eq_ignore_ascii_case("excluded") {
        "__mool_upsert_target"
    } else {
        &table.data.name
    }
}

impl Renderer {
    pub(super) fn render_values_grid(&self, rows: usize, cols: usize, sql: &mut String) {
        for row in 0..rows {
            if row > 0 {
                sql.push_str(", ");
            }
            sql.push('(');
            self.render_value_row(row, cols, sql);
            sql.push(')');
        }
    }

    pub(super) fn render_write_slots(
        &mut self,
        scope: &QueryScope,
        slots: &[WriteSlot],
        sql: &mut String,
    ) -> Result<(), QueryError> {
        for (idx, slot) in slots.iter().enumerate() {
            if idx > 0 {
                sql.push_str(", ");
            }
            sql.push_str(&self.render_write_slot(scope, slot)?);
        }
        Ok(())
    }

    pub(super) fn render_write_slot(
        &mut self,
        scope: &QueryScope,
        slot: &WriteSlot,
    ) -> Result<String, QueryError> {
        match slot {
            WriteSlot::Prebound(position) => Ok(self.placeholder(*position)),
            WriteSlot::Expr(expr) => self.render_expr(
                expr,
                RenderMode::MutationRoot {
                    source: &scope.source,
                    sources: &scope.mutation_sources,
                },
            ),
        }
    }

    pub(super) fn render_upsert(
        &self,
        columns: &[String],
        conflict: &[ColumnRef],
        sql: &mut String,
    ) -> Result<(), QueryError> {
        let update_columns = upsert_update_columns(columns, conflict)?;
        self.dialect_renderer
            .validate_feature(DialectFeature::Upsert)?;
        sql.push_str(
            &self
                .dialect_renderer
                .render_upsert(conflict, &update_columns)?,
        );
        Ok(())
    }

    pub(super) fn render_upsert_selected(
        &mut self,
        columns: &[String],
        conflict: &[ColumnRef],
        selected: Option<&[ColumnRef]>,
        guard: Option<(
            &super::super::handles::Table,
            &super::super::expr::Predicate,
        )>,
        sql: &mut String,
    ) -> Result<(), QueryError> {
        let defaults = upsert_update_columns(columns, conflict)?;
        let update_columns = match selected {
            Some(selected) => selected.iter().map(|column| column.name.as_ref()).collect(),
            None => defaults,
        };
        if guard.is_some() && update_columns.is_empty() {
            return Err(QueryError::BindError(
                "update_if requires at least one conflict update column".into(),
            ));
        }
        self.dialect_renderer
            .validate_feature(DialectFeature::Upsert)?;
        sql.push_str(
            &self
                .dialect_renderer
                .render_upsert(conflict, &update_columns)?,
        );
        if let Some((table, predicate)) = guard {
            sql.push_str(" WHERE ");
            sql.push_str(&self.render_expr(&predicate.node, RenderMode::ConflictUpdate(table))?);
        }
        Ok(())
    }

    fn render_value_row(&self, row: usize, cols: usize, sql: &mut String) {
        for col in 0..cols {
            if col > 0 {
                sql.push_str(", ");
            }
            let position = row * cols + col + 1;
            sql.push_str(&self.placeholder(position));
        }
    }
}
