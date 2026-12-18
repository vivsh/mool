//! Table, column, reference, and variable handles.
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::interfaces::{Model, Record};

use super::expr::{
    ColumnRef, Expr, ExprNode, IntoExpr, IntoSourceColumn, OrderExpr, Predicate, ValueNode,
};
use super::source::{Picked, PickedData, Source, SourceColumnRef, SourceMeta};
use super::traits::{
    HasCols, HasPrimaryKeyPredicate, IntoColumnRef, IntoSourceMeta, IntoTableSource,
};

/// Database table source handle.
#[derive(Debug, Clone, Eq)]
pub struct Table {
    pub(super) data: Arc<TableData>,
}

/// Typed table handle returned by `Model::table()`.
///
/// It carries the model type so `table.cols()` can return source-bound typed
/// columns without relying on static column constructors.
pub struct ModelTable<M>
where
    M: HasCols,
{
    table: Table,
    columns: <M as HasCols>::Columns,
    _marker: PhantomData<fn() -> M>,
}

impl<M> fmt::Debug for ModelTable<M>
where
    M: HasCols,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ModelTable").field(&self.table).finish()
    }
}

impl<M> Clone for ModelTable<M>
where
    M: HasCols,
{
    fn clone(&self) -> Self {
        Self {
            table: self.table.clone(),
            columns: self.columns.clone(),
            _marker: PhantomData,
        }
    }
}

#[derive(Debug, Eq)]
pub(super) struct TableData {
    pub(super) schema: Option<Arc<str>>,
    pub(super) name: Arc<str>,
    pub(super) columns: Option<Arc<[String]>>,
    pub(super) model: Option<ModelIdentity>,
    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    pub(super) search: Arc<crate::search::SearchTableMetadata>,
}

/// Logical model identity retained when a typed handle changes physical name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelIdentity {
    pub(super) schema: Option<Arc<str>>,
    pub(super) name: Arc<str>,
}

impl PartialEq for TableData {
    fn eq(&self, other: &Self) -> bool {
        self.schema == other.schema && self.name == other.name
    }
}

impl Hash for TableData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.schema.hash(state);
        self.name.hash(state);
    }
}

impl PartialEq for Table {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}

impl Hash for Table {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
    }
}

impl<M> PartialEq for ModelTable<M>
where
    M: HasCols,
{
    fn eq(&self, other: &Self) -> bool {
        self.table == other.table
    }
}

impl<M> Eq for ModelTable<M> where M: HasCols {}

impl<M> Hash for ModelTable<M>
where
    M: HasCols,
{
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.table.hash(state);
    }
}

/// Logical reference source handle for generated column shapes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reference {
    pub(super) outer: Option<VarId>,
    pub(super) name: Arc<str>,
}

/// Typed database column handle.
#[derive(Debug)]
pub struct Column<T> {
    pub(super) data: Arc<ColumnData>,
    _marker: PhantomData<fn() -> T>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ColumnData {
    pub(super) owner: ColumnOwner,
    pub(super) name: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum ColumnOwner {
    OuterRoot(VarId),
    Root(Table),
    Source(Source),
    Reference(Arc<str>),
}

impl<T> Clone for Column<T> {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for Column<T> {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}

impl<T> Eq for Column<T> {}

impl<T> Hash for Column<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
    }
}

/// Typed named placeholder handle.
#[derive(Debug)]
pub struct Var<T> {
    pub(super) data: Arc<VarData>,
    pub(super) _marker: PhantomData<fn() -> T>,
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct VarData {
    pub(super) id: VarId,
    pub(super) name: Option<Arc<str>>,
    pub(super) rust_type: &'static str,
}

/// Stable identity for a typed query placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VarId(u64);

static NEXT_VAR_ID: AtomicU64 = AtomicU64::new(1);

impl VarId {
    pub(in crate::queries) fn next() -> Self {
        Self(NEXT_VAR_ID.fetch_add(1, Ordering::Relaxed))
    }

    pub(in crate::queries) fn value(self) -> u64 {
        self.0
    }
}

impl<T> Clone for Var<T> {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for Var<T> {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}

impl<T> Eq for Var<T> {}

impl<T> Hash for Var<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
    }
}

impl<T> Var<T> {
    /// Adds a display name to this placeholder.
    pub fn named(mut self, name: &str) -> Self {
        self.data = Arc::new(VarData {
            id: self.data.id,
            name: Some(Arc::from(name)),
            rust_type: self.data.rust_type,
        });
        self
    }

    /// Returns this placeholder's optional display name.
    pub fn name(&self) -> Option<&str> {
        self.data.name.as_deref()
    }
}

impl Table {
    pub(super) fn new(schema: Option<&str>, name: &str) -> Self {
        Self {
            data: Arc::new(TableData {
                schema: schema.map(Arc::from),
                name: Arc::from(name),
                columns: None,
                model: None,
                #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
                search: Arc::new(crate::search::SearchTableMetadata::new()),
            }),
        }
    }

    fn with_columns(&self, columns: Vec<String>) -> Self {
        Self {
            data: Arc::new(TableData {
                schema: self.data.schema.clone(),
                name: self.data.name.clone(),
                columns: Some(Arc::from(columns)),
                model: self.data.model.clone(),
                #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
                search: self.data.search.clone(),
            }),
        }
    }

    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    fn with_metadata(
        &self,
        columns: Vec<String>,
        search: crate::search::SearchTableMetadata,
    ) -> Self {
        Self {
            data: Arc::new(TableData {
                schema: self.data.schema.clone(),
                name: self.data.name.clone(),
                columns: Some(Arc::from(columns)),
                model: self.data.model.clone(),
                search: Arc::new(search),
            }),
        }
    }

    fn with_model<M>(&self) -> Self
    where
        M: Record,
    {
        Self {
            data: Arc::new(TableData {
                schema: self.data.schema.clone(),
                name: self.data.name.clone(),
                columns: self.data.columns.clone(),
                model: Some(ModelIdentity {
                    schema: M::record_table_schema().map(Arc::from),
                    name: Arc::from(M::record_table_name()),
                }),
                #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
                search: self.data.search.clone(),
            }),
        }
    }

    /// Returns a table handle with a schema name.
    #[doc(hidden)]
    pub fn schema(&self, schema: &str) -> Self {
        Self::new(Some(schema), &self.data.name)
    }

    /// Returns a typed column handle for this table.
    #[doc(hidden)]
    pub fn col<T>(&self, name: &str) -> Column<T> {
        Column::new(ColumnOwner::Root(self.clone()), name)
    }
}

impl<M> ModelTable<M>
where
    M: HasCols,
{
    /// Creates a model-typed table wrapper around an internal table source.
    #[doc(hidden)]
    pub fn new(table: Table) -> Self {
        let table = table.with_model::<M>();
        let columns = M::cols_for_table(&table);
        Self {
            table,
            columns,
            _marker: PhantomData,
        }
    }

    /// Binds generated outer columns without changing the physical table identity.
    #[doc(hidden)]
    pub fn lateral_root(table: &Table, binding: &Reference) -> Result<Self, crate::QueryError>
    where
        M: Model,
    {
        if !table.data.model.as_ref().is_some_and(|m| {
            m.name.as_ref() == M::table_name() && m.schema.as_deref() == M::table_schema()
        }) {
            return Err(crate::QueryError::InvalidProjection(
                "lateral requires its typed model root".into(),
            ));
        }
        Ok(Self {
            table: table.clone(),
            columns: M::cols_for_reference(binding),
            _marker: PhantomData,
        })
    }

    /// Creates a model table with known record columns for validation.
    #[doc(hidden)]
    pub fn new_with_columns(table: Table, columns: Vec<String>) -> Self {
        Self::new(table.with_columns(columns))
    }

    /// Creates a model table with columns and table-bound capability metadata.
    #[doc(hidden)]
    #[cfg(any(feature = "text-search", feature = "fuzzy-search", feature = "vector"))]
    pub fn new_with_metadata(
        table: Table,
        columns: Vec<String>,
        search: crate::search::SearchTableMetadata,
    ) -> Self {
        Self::new(table.with_metadata(columns, search))
    }

    fn as_table(&self) -> &Table {
        &self.table
    }

    pub(crate) fn table_source(&self) -> Table {
        self.table.clone()
    }
}

impl<M> ModelTable<M>
where
    M: Model + HasCols,
{
    /// Returns source-bound typed columns for this table handle.
    pub fn cols(&self) -> <M as HasCols>::Columns {
        self.columns.clone()
    }

    /// Matches the complete primary key using this handle's physical columns.
    /// Composite keys use the tuple order defined by [`Model::PrimaryKey`].
    pub fn pk_eq(&self, key: M::PrimaryKey) -> Predicate
    where
        M: HasPrimaryKeyPredicate,
    {
        M::pk_predicate(&self.columns, key)
    }

    /// Matches any complete primary key on this table. An empty collection matches no rows.
    /// Keys must use the exact model key type and fit the backend's statement limits.
    pub fn pk_in(&self, keys: impl IntoIterator<Item = M::PrimaryKey>) -> Predicate
    where
        M: HasPrimaryKeyPredicate,
    {
        M::pk_in_predicate(&self.columns, keys)
    }

    /// Picks one table column for an `IN (SELECT ...)` predicate.
    pub fn pick<T>(&self, column: &Column<T>) -> Picked<T> {
        let source = Source::Table(self.table.clone());
        Picked {
            data: Arc::new(PickedData {
                source: source.clone(),
                column: SourceColumnRef {
                    source,
                    owner: Some(Source::Table(self.table.clone())),
                    name: column.data.name.clone(),
                },
            }),
            _marker: PhantomData,
        }
    }
}

impl<M> IntoSourceMeta for ModelTable<M>
where
    M: HasCols,
{
    fn source_meta(&self) -> SourceMeta {
        SourceMeta::table(&self.table)
    }
}

impl<M> IntoSourceMeta for &ModelTable<M>
where
    M: HasCols,
{
    fn source_meta(&self) -> SourceMeta {
        SourceMeta::table(&self.table)
    }
}

impl<M> Deref for ModelTable<M>
where
    M: HasCols,
{
    type Target = <M as HasCols>::Columns;

    fn deref(&self) -> &Self::Target {
        &self.columns
    }
}

impl Reference {
    /// Returns a typed column handle owned by this logical reference.
    #[doc(hidden)]
    pub fn col<T>(&self, name: &str) -> Column<T> {
        Column::new(
            self.outer.map_or_else(
                || ColumnOwner::Reference(self.name.clone()),
                ColumnOwner::OuterRoot,
            ),
            name,
        )
    }
}

impl<T> Column<T> {
    pub(super) fn new(owner: ColumnOwner, name: &str) -> Self {
        Self {
            data: Arc::new(ColumnData {
                owner,
                name: Arc::from(name),
            }),
            _marker: PhantomData,
        }
    }

    /// Erases the Rust value type for advanced dynamic column collections.
    pub fn column_ref(&self) -> ColumnRef {
        self.into_column_ref()
    }

    /// Equality predicate.
    pub fn eq<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("=", rhs)
    }

    /// Inequality predicate.
    pub fn ne<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("!=", rhs)
    }

    /// Less-than predicate.
    pub fn lt<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("<", rhs)
    }

    /// Less-than-or-equal predicate.
    pub fn lte<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("<=", rhs)
    }

    /// Greater-than predicate.
    pub fn gt<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare(">", rhs)
    }

    /// Greater-than-or-equal predicate.
    pub fn gte<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare(">=", rhs)
    }

    /// Tests whether this column is SQL `NULL`.
    pub fn is_null(&self) -> Predicate {
        self.expr().is_null()
    }

    /// Tests whether this column is not SQL `NULL`.
    pub fn is_not_null(&self) -> Predicate {
        self.expr().is_not_null()
    }

    /// Tests whether this column is within an inclusive range.
    pub fn between<L, U>(&self, lower: L, upper: U) -> Predicate
    where
        L: IntoExpr<T>,
        U: IntoExpr<T>,
    {
        self.expr().between(lower, upper)
    }

    /// Tests whether this column is outside an inclusive range.
    pub fn not_between<L, U>(&self, lower: L, upper: U) -> Predicate
    where
        L: IntoExpr<T>,
        U: IntoExpr<T>,
    {
        self.expr().not_between(lower, upper)
    }

    /// SQL `IN (subquery)` predicate.
    pub fn in_<R>(&self, rhs: R) -> Predicate
    where
        R: IntoSourceColumn<T>,
    {
        Predicate::new(ExprNode::InSource {
            left: Box::new(self.expr().node),
            source: rhs.into_source_column(),
        })
    }

    /// SQL `IN (...)` predicate for an explicit value list.
    pub fn in_values<I>(&self, values: I) -> Predicate
    where
        I: IntoIterator<Item = T>,
        T: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        super::expr::in_list(self, values.into_iter().map(super::api::val))
    }

    /// SQL `NOT IN (...)` predicate for an explicit value list.
    pub fn not_in_values<I>(&self, values: I) -> Predicate
    where
        I: IntoIterator<Item = T>,
        T: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        super::expr::not_in_list(self, values.into_iter().map(super::api::val))
    }

    /// Adds this column to another typed expression.
    pub fn plus<R>(&self, rhs: R) -> Expr<T>
    where
        R: IntoExpr<T>,
    {
        self.expr().plus(rhs)
    }

    /// Subtracts a typed expression from this column.
    pub fn minus<R>(&self, rhs: R) -> Expr<T>
    where
        R: IntoExpr<T>,
    {
        self.expr().minus(rhs)
    }

    /// Multiplies this column by a typed expression.
    pub fn times<R>(&self, rhs: R) -> Expr<T>
    where
        R: IntoExpr<T>,
    {
        self.expr().times(rhs)
    }

    /// Divides this column by a typed expression.
    pub fn divide_by<R>(&self, rhs: R) -> Expr<T>
    where
        R: IntoExpr<T>,
    {
        self.expr().divide_by(rhs)
    }

    /// Computes the remainder after division by a typed expression.
    pub fn modulo<R>(&self, rhs: R) -> Expr<T>
    where
        R: IntoExpr<T>,
    {
        self.expr().modulo(rhs)
    }

    /// Ascending order expression.
    pub fn asc(&self) -> OrderExpr {
        self.expr().asc()
    }

    /// Descending order expression.
    pub fn desc(&self) -> OrderExpr {
        self.expr().desc()
    }

    fn compare<R>(&self, op: &'static str, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        Predicate::new(ExprNode::Binary {
            left: Box::new(self.expr().node),
            op,
            right: Box::new(rhs.into_expr().node),
        })
    }

    fn expr(&self) -> Expr<T> {
        Expr::new(ExprNode::Column(ColumnRef {
            owner: self.data.owner.clone(),
            name: self.data.name.clone(),
        }))
    }
}

impl Column<String> {
    /// SQL LIKE predicate for text columns.
    pub fn like<R>(&self, rhs: R) -> Predicate
    where
        R: IntoExpr<String>,
    {
        self.compare("LIKE", rhs)
    }

    #[cfg(feature = "postgres")]
    pub(crate) fn compare_text<R>(&self, op: &'static str, rhs: R) -> Predicate
    where
        R: IntoExpr<String>,
    {
        self.compare(op, rhs)
    }
}

impl<T> IntoExpr<T> for Column<T> {
    fn into_expr(self) -> Expr<T> {
        self.expr()
    }
}

impl<T> IntoExpr<T> for &Column<T> {
    fn into_expr(self) -> Expr<T> {
        self.expr()
    }
}

impl<T> IntoExpr<T> for Var<T> {
    fn into_expr(self) -> Expr<T> {
        (&self).into_expr()
    }
}

impl<T> IntoExpr<T> for &Var<T> {
    fn into_expr(self) -> Expr<T> {
        Expr::new(ExprNode::Value(ValueNode::Var {
            id: self.data.id,
            name: self.data.name.clone(),
            rust_type: self.data.rust_type,
        }))
    }
}

impl IntoTableSource for Table {
    fn into_table_source(self) -> Source {
        Source::Table(self)
    }
}

impl IntoTableSource for &Table {
    fn into_table_source(self) -> Source {
        Source::Table(self.clone())
    }
}

impl<M> IntoTableSource for ModelTable<M>
where
    M: HasCols,
{
    fn into_table_source(self) -> Source {
        Source::Table(self.table)
    }
}

impl<M> IntoTableSource for &ModelTable<M>
where
    M: HasCols,
{
    fn into_table_source(self) -> Source {
        Source::Table(self.as_table().clone())
    }
}

impl<T> IntoColumnRef for Column<T> {
    fn into_column_ref(self) -> ColumnRef {
        (&self).into_column_ref()
    }
}

impl<T> IntoColumnRef for &Column<T> {
    fn into_column_ref(self) -> ColumnRef {
        ColumnRef {
            owner: self.data.owner.clone(),
            name: self.data.name.clone(),
        }
    }
}
