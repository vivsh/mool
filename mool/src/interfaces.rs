use std::hash::Hash;
use std::marker::PhantomData;

use crate::backend::{Arguments, Row};
use crate::relations::ReferenceMeta;

/// Fluent metadata descriptor for a [`Record`].
///
/// This is the pure-Rust surface that `#[derive(Record)]` delegates to. The
/// same record can be described by hand without the macro by implementing
/// [`Record::record_schema`] with this builder; only the type-directed
/// scan/bind methods then need to be provided.
#[derive(Clone, Debug)]
pub struct RecordSchema<T> {
    pub(crate) table_name: &'static str,
    pub(crate) table_schema: Option<&'static str>,
    pub(crate) root_name: Option<&'static str>,
    pub(crate) references: Vec<ReferenceMeta>,
    pub(crate) lateral_fields: Vec<crate::queries::lateral::LateralField>,
    pub(crate) column_names: Vec<String>,
    pub(crate) insert_column_names: Vec<String>,
    pub(crate) update_column_names: Vec<String>,
    _marker: PhantomData<fn() -> T>,
}

impl<T> RecordSchema<T> {
    /// Starts a record schema rooted at `table_name`.
    pub fn new(table_name: &'static str) -> Self {
        Self {
            table_name,
            table_schema: None,
            root_name: None,
            references: Vec::new(),
            lateral_fields: Vec::new(),
            column_names: Vec::new(),
            insert_column_names: Vec::new(),
            update_column_names: Vec::new(),
            _marker: PhantomData,
        }
    }

    /// Registers a generated typed lateral provider. Building metadata never calls it.
    #[doc(hidden)]
    pub fn lateral(
        mut self,
        name: &'static str,
        join: crate::JoinType,
        build: crate::queries::lateral::Provider,
    ) -> Self {
        self.lateral_fields
            .push(crate::queries::lateral::LateralField { name, join, build });
        self
    }

    /// Sets the optional table schema.
    pub fn schema(mut self, schema: impl Into<Option<&'static str>>) -> Self {
        self.table_schema = schema.into();
        self
    }

    /// Sets the logical root alias used when scanning from a joined query.
    pub fn root(mut self, root: impl Into<Option<&'static str>>) -> Self {
        self.root_name = root.into();
        self
    }

    /// Appends a single joined reference.
    pub fn reference(mut self, reference: ReferenceMeta) -> Self {
        self.references.push(reference);
        self
    }

    /// Replaces the joined references.
    pub fn references(mut self, references: Vec<ReferenceMeta>) -> Self {
        self.references = references;
        self
    }

    /// Appends a single scan column name.
    pub fn column(mut self, name: impl Into<String>) -> Self {
        self.column_names.push(name.into());
        self
    }

    /// Replaces the scan column names.
    pub fn columns(mut self, columns: Vec<String>) -> Self {
        self.column_names = columns;
        self
    }

    /// Appends a column accepted by insert operations.
    pub fn insert_column(mut self, name: impl Into<String>) -> Self {
        self.insert_column_names.push(name.into());
        self
    }

    /// Replaces columns accepted by insert operations.
    pub fn insert_columns(mut self, columns: Vec<String>) -> Self {
        self.insert_column_names = columns;
        self
    }

    /// Appends a column accepted by update operations.
    pub fn update_column(mut self, name: impl Into<String>) -> Self {
        self.update_column_names.push(name.into());
        self
    }

    /// Replaces columns accepted by update operations.
    pub fn update_columns(mut self, columns: Vec<String>) -> Self {
        self.update_column_names = columns;
        self
    }
}

/// Fluent metadata descriptor for a [`Model`].
///
/// Wraps a [`RecordSchema`] and adds the primary-key column identity so a model
/// can be described by hand without the derive macro.
#[derive(Clone, Debug)]
pub struct ModelSchema<T> {
    pub(crate) record: RecordSchema<T>,
    pub(crate) primary_key_columns: &'static [&'static str],
    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    pub(crate) search: crate::search::SearchTableMetadata,
}

impl<T> ModelSchema<T> {
    /// Builds a model schema from a record schema and its primary-key columns.
    pub fn new(record: RecordSchema<T>, primary_key_columns: &'static [&'static str]) -> Self {
        Self {
            record,
            primary_key_columns,
            #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
            search: crate::search::SearchTableMetadata::new(),
        }
    }

    /// The underlying record metadata for this model.
    pub fn record(&self) -> &RecordSchema<T> {
        &self.record
    }

    /// Primary-key column names in declaration order.
    pub fn primary_key_columns(&self) -> &'static [&'static str] {
        self.primary_key_columns
    }

    /// Replaces the table-bound search capability metadata.
    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    pub fn search(mut self, search: crate::search::SearchTableMetadata) -> Self {
        self.search = search;
        self
    }

    /// Search capabilities declared for this model table.
    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    pub fn search_metadata(&self) -> &crate::search::SearchTableMetadata {
        &self.search
    }
}

/// Reusable database row/value shape.
///
/// A record describes columns that can be scanned from query results and bound
/// into insert or update statements. Table-backed records should derive
/// [`Model`] to add table identity and primary-key metadata.
///
/// The only required method is [`Record::record_schema`]; all metadata accessors
/// default to reading it, so the derive macro stays thin and a hand-written
/// record only supplies the schema plus its scan/bind behavior.
///
/// A lateral field must have the provider's row type:
/// ```compile_fail
/// use mool as db;
/// use db::prelude::*;
/// #[derive(Clone, db::Model)] struct Parent { id: i64 }
/// #[derive(db::Record)] struct Child { id: i64 }
/// fn wrong(_: &db::queries::ModelTable<Parent>) -> db::queries::Subquery<Parent> {
///     db::from(&Parent::table()).all::<Parent>().subquery()
/// }
/// #[derive(db::Record)] struct ResultRow {
///     #[column(flatten)] parent: Parent,
///     #[column(lateral = wrong)] child: Option<Child>,
/// }
/// ```
/// A projection cannot mix explicitly prefetched collections with lateral fields:
/// ```compile_fail
/// use mool as db;
/// use db::prelude::*;
/// #[derive(Clone, db::Model)] struct Parent { id: i64 }
/// struct Children;
/// fn latest(p: &db::queries::ModelTable<Parent>) -> db::queries::Subquery<Parent> {
///     db::from(p).slice::<Parent>(0, 1).subquery()
/// }
/// #[derive(db::Record)] struct Mixed {
///     #[column(flatten)] parent: Parent,
///     #[column(lateral = latest)] latest: Option<Parent>,
///     #[column(prefetch = Children)] children: Vec<Parent>,
/// }
/// ```
pub trait Record: Sized {
    /// Whether this row declares explicitly hydrated collections.
    #[doc(hidden)]
    const HAS_PREFETCH: bool = false;
    /// How deeply lateral fields are embedded (zero, direct, or nested).
    #[doc(hidden)]
    const LATERAL_DEPTH: u8 = 0;
    /// Fluent metadata descriptor for this record.
    fn record_schema() -> RecordSchema<Self>;

    /// Root table name used when this record is selected.
    fn record_table_name() -> &'static str {
        Self::record_schema().table_name
    }

    /// Optional root schema used when this record is selected.
    fn record_table_schema() -> Option<&'static str> {
        Self::record_schema().table_schema
    }

    /// Logical root name used when this record is scanned from a joined query.
    fn record_root_name() -> Option<&'static str> {
        Self::record_schema().root_name
    }

    /// References that must be joined when this record is selected.
    fn record_references() -> Vec<ReferenceMeta> {
        Self::record_schema().references
    }

    /// Columns read by this record in scan order.
    fn record_column_names() -> Vec<String> {
        Self::record_schema().column_names
    }

    /// Columns written by inserts in bind order.
    fn record_insert_column_names() -> Vec<String> {
        Self::record_schema().insert_column_names
    }

    /// Columns written by updates in bind order.
    fn record_update_column_names() -> Vec<String> {
        Self::record_schema().update_column_names
    }

    /// Binds this record's insert values into SQL arguments.
    fn record_bind_insert_values(&self, _args: &mut Arguments<'static>) -> Result<(), sqlx::Error> {
        Ok(())
    }

    /// Binds selected insert columns in the requested order.
    fn record_bind_insert_selected(
        &self,
        columns: &[&str],
        args: &mut Arguments<'static>,
    ) -> Result<(), sqlx::Error> {
        let expected = Self::record_insert_column_names();
        if columns.len() != expected.len() {
            return Err(sqlx::Error::Protocol(
                "record does not support selective binding".to_string(),
            ));
        }
        if columns.iter().zip(expected.iter()).all(|(a, b)| *a == b) {
            return self.record_bind_insert_values(args);
        }
        Err(sqlx::Error::Protocol(
            "record does not support selective binding".to_string(),
        ))
    }

    /// Binds this record's update values into SQL arguments.
    fn record_bind_update_values(&self, _args: &mut Arguments<'static>) -> Result<(), sqlx::Error> {
        Ok(())
    }

    /// Binds selected update values and model key values in requested order.
    fn record_bind_update_selected(
        &self,
        columns: &[&str],
        args: &mut Arguments<'static>,
    ) -> Result<(), sqlx::Error> {
        let expected = Self::record_update_column_names();
        if columns.len() == expected.len()
            && columns.iter().zip(expected.iter()).all(|(a, b)| *a == b)
        {
            return self.record_bind_update_values(args);
        }
        Err(sqlx::Error::Protocol(
            "record does not support selective update binding".to_string(),
        ))
    }

    /// Scan this record from the current ordered row position.
    fn record_scan_ordered(_row: &Row, _start_idx: &mut usize) -> Result<Self, sqlx::Error> {
        Err(sqlx::Error::Protocol(
            "record does not support row scanning".to_string(),
        ))
    }

    /// Scan this record by column names.
    fn record_scan_unordered(_row: &Row) -> Result<Self, sqlx::Error> {
        Err(sqlx::Error::Protocol(
            "record does not support unordered row scanning".to_string(),
        ))
    }

    /// Scan this record from the start of a row.
    fn record_scan(row: &Row) -> Result<Self, sqlx::Error> {
        let mut idx = 0;
        Self::record_scan_ordered(row, &mut idx)
    }
}

/// Columnar representation generated for efficient backend batch strategies.
///
/// Derived records transpose writable fields into typed vectors without
/// referring to a database backend. Manual records may implement this trait to
/// opt into strategies such as PostgreSQL `UNNEST`.
pub trait BatchRecord: Record {
    /// Nested tuple of writable column vectors in record bind order.
    type BatchColumns;

    /// Transposes row-oriented values into writable column vectors.
    fn batch_columns(rows: &[Self]) -> Result<Self::BatchColumns, sqlx::Error>;
}

/// Table-backed database record with schema and primary-key metadata.
pub trait Model: Record + crate::schema::IntoTable {
    type PrimaryKey: Clone + Hash + Eq;

    /// Fluent model metadata descriptor.
    fn model_schema() -> ModelSchema<Self>
    where
        Self: Sized;

    /// Database table name for this model.
    fn table_name() -> &'static str {
        Self::record_table_name()
    }

    /// Optional database schema for this model table.
    fn table_schema() -> Option<&'static str> {
        Self::record_table_schema()
    }

    /// Typed table handle used by the source-first query API.
    fn table() -> crate::queries::__private::ModelTable<Self>
    where
        Self: Sized + crate::queries::__private::HasCols,
    {
        model_table::<Self>(Self::table_name())
    }

    /// Return this row's primary-key value.
    fn primary_key(&self) -> Self::PrimaryKey;

    /// Primary-key column names in declaration order.
    fn primary_key_columns() -> &'static [&'static str]
    where
        Self: Sized,
    {
        Self::model_schema().primary_key_columns
    }

    /// Single primary-key column name when the model uses a one-column key.
    fn primary_key_column() -> Option<&'static str>
    where
        Self: Sized,
    {
        match Self::primary_key_columns() {
            [column] => Some(*column),
            _ => None,
        }
    }
}

/// Compile-time table-name prefix used to bind models to independent tables.
///
/// The prefix is appended exactly as declared. It changes only table handles
/// and schema registrations explicitly constructed through this trait; model
/// relation metadata and foreign-key targets are not rewritten.
pub trait TablePrefix {
    /// Exact fragment prepended to a model's declared table name.
    const PREFIX: &'static str;

    /// Returns the physical table name for `M` under this prefix.
    fn table_name<M>() -> String
    where
        M: Model,
    {
        format!("{}{}", Self::PREFIX, M::table_name())
    }

    /// Returns a typed model table bound to this prefix.
    ///
    /// Identifier validation remains deferred to query planning so invalid
    /// names use Mool's existing structured query error path.
    fn table<M>() -> crate::queries::__private::ModelTable<M>
    where
        M: Model + crate::queries::__private::HasCols,
    {
        model_table::<M>(&Self::table_name::<M>())
    }
}

/// Identity table prefix used by applications that keep model table names unchanged.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPrefix;

impl TablePrefix for NoPrefix {
    const PREFIX: &'static str = "";
}

/// Builds a typed model table for one resolved physical table name.
fn model_table<M>(name: &str) -> crate::queries::__private::ModelTable<M>
where
    M: Model + crate::queries::__private::HasCols,
{
    let table = match M::table_schema() {
        Some(schema) => crate::queries::__private::table_schema(schema, name),
        None => crate::queries::__private::table(name),
    };
    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    {
        let schema = M::model_schema();
        crate::queries::__private::ModelTable::new_with_metadata(
            table,
            M::record_column_names(),
            schema.search,
        )
    }
    #[cfg(not(any(feature = "text-search", feature = "fuzzy-search", feature = "vector")))]
    {
        crate::queries::__private::ModelTable::new_with_columns(table, M::record_column_names())
    }
}
