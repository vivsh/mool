//! Query-local metadata for projection-owned correlated subqueries.
use super::handles::{Reference, Table};
use super::render::SelectModel;
use super::source::{CteBody, Source, Subquery, SubquerySource};
use super::traits::Projectable;
use crate::{JoinType, QueryError, Record};

pub type Provider = fn(&Table, &Reference) -> Result<SubquerySource, QueryError>;

#[derive(Clone, Debug)]
pub(crate) struct LateralField {
    pub name: &'static str,
    pub join: JoinType,
    pub build: Provider,
}

pub(super) fn source_model(source: &Source) -> Option<&SelectModel> {
    match source {
        Source::Subquery(body) => Some(&body.data.model),
        Source::Cte(cte) => match &cte.data.body {
            CteBody::Select(select) => Some(&select.model),
            _ => None,
        },
        Source::Table(_) => None,
    }
}

pub(super) fn materialized<T: Record>(source: &Source) -> bool {
    source_model(source).is_some_and(|model| {
        !model.lateral_fields.is_empty() && model.result_type == std::any::type_name::<T>()
    })
}

impl SelectModel {
    pub(in crate::queries) fn reads_lateral_slots(&self) -> bool {
        !self.lateral_fields.is_empty()
            && source_model(&self.source)
                .is_some_and(|m| m.result_type == self.result_type && !m.lateral_fields.is_empty())
    }

    pub(in crate::queries) fn wire_name(&self, index: usize) -> String {
        let column = &self.columns[index];
        if column.contains('.') {
            format!("__mool_field_{index}")
        } else {
            column.clone()
        }
    }
}

impl<T: Projectable> Subquery<T> {
    /// Erases a type-checked provider result after checking its projection boundary.
    #[doc(hidden)]
    pub fn lateral_body(self) -> Result<SubquerySource, QueryError> {
        self.data.scope.validate_scope_errors()?;
        if T::HAS_PREFETCH || !self.data.model.lateral_fields.is_empty() {
            return Err(QueryError::InvalidProjection(
                "lateral providers cannot contain prefetch or lateral fields".into(),
            ));
        }
        Ok(SubquerySource { data: self.data })
    }
}
