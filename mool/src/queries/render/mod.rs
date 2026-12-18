//! Dialect-aware SQL rendering, planning, and validation engine.
use indexmap::IndexMap;
use std::any::type_name;
use std::collections::{HashMap, HashSet};

use crate::argvalue::ArgValue;
use crate::interfaces::Record;
use crate::placeholders::Dialect;
use crate::relations::ReferenceMeta;

use super::dialect::{self, DialectRenderer};
use super::handles::VarId;
use super::plan::ParamSpec;
use super::source::Source;
use super::validate::{
    source_alias, source_key, validate_identifier, validate_reference, validate_source_shape,
};
use crate::QueryError;

mod expr;
mod lateral;
mod params;
mod projection;
#[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
mod search;
mod sources;
mod statements;
mod write;

#[derive(Clone)]
pub(super) struct SelectModel {
    pub(super) source: Source,
    pub(super) root_alias: String,
    pub(super) scan_root_alias: String,
    pub(super) references: IndexMap<String, ReferenceMeta>,
    pub(super) columns: Vec<String>,
    pub(in crate::queries) lateral_fields: Vec<super::lateral::LateralField>,
    pub(in crate::queries) outer: Option<(VarId, String, bool)>,
    pub(super) result_type: &'static str,
}

#[derive(Clone, Copy)]
pub(super) enum RenderMode<'a> {
    Select(&'a SelectModel),
    ConflictUpdate(&'a super::handles::Table),
    MutationRoot {
        source: &'a Source,
        sources: &'a [Source],
    },
}

pub(super) fn mutation_source_alias(index: usize) -> String {
    format!("__mool_source_{index}")
}

impl SelectModel {
    pub(super) fn new<T>(source: &Source) -> Result<Self, QueryError>
    where
        T: Record,
    {
        Self::new_with_self::<T>(source, false)
    }

    /// Uses the recursive source's own alias even when every row field is projected from references.
    pub(super) fn new_with_self<T>(
        source: &Source,
        recursive_step: bool,
    ) -> Result<Self, QueryError>
    where
        T: Record,
    {
        if T::LATERAL_DEPTH > 1 || (T::LATERAL_DEPTH != 0 && T::HAS_PREFETCH) {
            return Err(QueryError::InvalidProjection(
                "nested lateral and lateral with prefetch are not supported".into(),
            ));
        }
        if !super::lateral::materialized::<T>(source) {
            validate_source_shape::<T>(source)?;
        }
        let schema = T::record_schema();
        let scan_root_alias = if recursive_step {
            source_key(source).2.to_string()
        } else {
            schema.root_name.unwrap_or(schema.table_name).to_string()
        };
        validate_identifier(&scan_root_alias)?;
        let root_alias = source_alias(source, &scan_root_alias);
        validate_identifier(&root_alias)?;
        let references = validated_references(schema.references, &root_alias, &scan_root_alias)?;
        Ok(Self {
            source: source.clone(),
            root_alias,
            scan_root_alias,
            references,
            lateral_fields: schema.lateral_fields,
            outer: None,
            columns: schema.column_names,
            result_type: type_name::<T>(),
        })
    }

    /// Builds a projection-free model over a source for aggregate terminals
    /// (`count`, `scalar`, `exists`). Only root-table columns are addressable;
    /// joined references require a row-shaped `Record` projection instead.
    pub(super) fn source_only(source: &Source) -> Result<Self, QueryError> {
        let scan_root_alias = source_key(source).2.to_string();
        validate_identifier(&scan_root_alias)?;
        let root_alias = source_alias(source, &scan_root_alias);
        validate_identifier(&root_alias)?;
        Ok(Self {
            source: source.clone(),
            root_alias,
            scan_root_alias,
            references: IndexMap::new(),
            lateral_fields: Vec::new(),
            outer: None,
            columns: Vec::new(),
            result_type: "",
        })
    }

    pub(super) fn deferred<T>(source: &Source) -> Self
    where
        T: Record,
    {
        let schema = T::record_schema();
        let scan_root_alias = schema.root_name.unwrap_or(schema.table_name).to_string();
        let root_alias = source_alias(source, &scan_root_alias);
        let references = schema
            .references
            .into_iter()
            .map(|reference| (reference.logical_name.to_string(), reference))
            .collect();
        Self {
            source: source.clone(),
            root_alias,
            scan_root_alias,
            references,
            lateral_fields: schema.lateral_fields,
            outer: None,
            columns: schema.column_names,
            result_type: type_name::<T>(),
        }
    }
}

fn validated_references(
    references: Vec<ReferenceMeta>,
    root_alias: &str,
    scan_root_alias: &str,
) -> Result<IndexMap<String, ReferenceMeta>, QueryError> {
    let mut validated = IndexMap::new();
    for reference in references {
        validate_reference(&reference)?;
        let name = reference.logical_name.to_string();
        if name == root_alias || name == scan_root_alias || validated.contains_key(&name) {
            return Err(QueryError::BindError(format!(
                "duplicate or colliding query alias '{name}'"
            )));
        }
        validated.insert(name, reference);
    }
    Ok(validated)
}

pub(super) struct Renderer {
    dialect: Dialect,
    dialect_renderer: &'static dyn DialectRenderer,
    params: IndexMap<String, PlannedParam>,
    bind_order: Vec<String>,
    var_names: HashMap<VarId, String>,
    named_vars: HashSet<String>,
    var_counter: usize,
    value_counter: usize,
    prebound_count: usize,
}

pub(super) struct PlannedParam {
    spec: ParamSpec,
    value: Option<ArgValue>,
}

impl Renderer {
    pub(super) fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            dialect_renderer: dialect::renderer(dialect),
            params: IndexMap::new(),
            bind_order: Vec::new(),
            var_names: HashMap::new(),
            named_vars: HashSet::new(),
            var_counter: 0,
            value_counter: 0,
            prebound_count: 0,
        }
    }

    pub(super) fn with_prebound(dialect: Dialect, prebound_count: usize) -> Self {
        Self {
            prebound_count,
            ..Self::new(dialect)
        }
    }

    pub(super) fn dialect(&self) -> Dialect {
        self.dialect
    }
}
