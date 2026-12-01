//! Query scope composition and returning-scope helpers.
use std::any::{TypeId, type_name};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::Arc;

use crate::argvalue::ArgValue;
use crate::commons::Arguments;
use crate::filters::{FilterBuilder, Filterable};
use crate::interfaces::{Model, Record};
use crate::placeholders::Dialect;
use crate::sorting::{SortBuilder, Sortable};

use super::batch::BatchInsertMode;
use super::binds::validate_output_assignments;
use super::expr::{ExprNode, IntoExpr, OrderExpr, Predicate};
use super::handles::{Var, VarId};
use super::output::{IntoOutputTarget, SelectAssignment, select_assignment};
use super::plan::QueryPlan;
use super::render::SelectModel;
use super::source::{
    Cte, CteBody, CteData, CteSelect, CteSource, ProjectionSource, RecursiveCteRef, Source,
    Subquery, SubqueryData, SubquerySource,
};
use super::traits::{IntoTableSource, Projectable};
use super::validate::{
    generated_source_name, validate_returning_projection, validate_returning_supported,
};
use super::values::WriteInput;
use crate::QueryError;
#[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
use crate::query_error::LockMode;
#[cfg(any(feature = "postgres", feature = "mysql"))]
use crate::query_error::LockWait;

/// Composable query scope rooted at one table.
#[derive(Clone)]
pub struct QueryScope {
    pub(super) source: Source,
    pub(super) mutation_sources: Vec<Source>,
    pub(super) ctes: Vec<CteSource>,
    pub(super) filters: Vec<Predicate>,
    pub(super) groups: Vec<ExprNode>,
    pub(super) having: Vec<Predicate>,
    pub(super) orders: Vec<OrderExpr>,
    pub(super) distinct: bool,
    pub(super) distinct_on: Vec<ExprNode>,
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
    pub(super) lock: Option<LockMode>,
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    pub(super) lock_wait: Option<LockWait>,
    pub(super) output_assignments: Vec<SelectAssignment>,
    pub(super) binds: HashMap<VarId, ArgValue>,
    pub(super) errors: Vec<QueryError>,
}

/// Write scope that returns rows through a `RETURNING` projection.
pub struct ReturningScope<R> {
    pub(super) scope: QueryScope,
    pub(super) _marker: PhantomData<fn() -> R>,
}

impl QueryScope {
    pub(super) fn new(source: Source) -> Self {
        Self {
            source,
            mutation_sources: Vec::new(),
            ctes: Vec::new(),
            filters: Vec::new(),
            groups: Vec::new(),
            having: Vec::new(),
            orders: Vec::new(),
            distinct: false,
            distinct_on: Vec::new(),
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
            lock: None,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            lock_wait: None,
            output_assignments: Vec::new(),
            binds: HashMap::new(),
            errors: Vec::new(),
        }
    }

    /// Attaches one typed table, CTE, or subquery to a mutation statement.
    pub(crate) fn with_mutation_source<S>(mut self, source: S) -> Self
    where
        S: IntoTableSource,
    {
        let source = source.into_table_source();
        let label = super::validate::source_label(&source);
        if source == self.source {
            self.errors.push(QueryError::MutationTargetSource { label });
        } else if self.mutation_sources.contains(&source) {
            self.errors
                .push(QueryError::DuplicateMutationSource { label });
        } else {
            self.mutation_sources.push(source);
        }
        self
    }

    /// Adds a WHERE predicate.
    pub fn filter(mut self, predicate: Predicate) -> Self {
        self.filters.push(predicate);
        self
    }

    /// Applies a typed, model-bound filter to this query's WHERE clause.
    pub fn filter_with<F>(mut self, filter: &F) -> Self
    where
        F: Filterable,
    {
        let builder = FilterBuilder::new(<F::Model as crate::Model>::table());
        self.filters
            .extend(filter.apply_filter(builder).into_predicates());
        self
    }

    /// Adds a GROUP BY expression.
    pub fn group_by<T>(mut self, expr: impl IntoExpr<T>) -> Self {
        self.groups.push(expr.into_expr().node);
        self
    }

    /// Adds a HAVING predicate.
    pub fn having(mut self, predicate: Predicate) -> Self {
        self.having.push(predicate);
        self
    }

    /// Adds an ORDER BY expression.
    pub fn sort(mut self, order: OrderExpr) -> Self {
        self.orders.push(order);
        self
    }

    /// Applies a typed, model-bound ordering to this query's ORDER BY clause.
    pub fn sort_with<S>(mut self, ordering: &S) -> Self
    where
        S: Sortable,
    {
        let builder = SortBuilder::new(<S::Model as crate::Model>::table());
        self.orders
            .extend(ordering.apply_sort(builder).into_orders());
        self
    }

    /// Removes duplicate rows from row-returning select terminals.
    pub fn distinct(mut self) -> Self {
        if !self.distinct_on.is_empty() {
            self.errors.push(QueryError::InvalidModifier {
                modifier: "distinct",
                terminal: "a DISTINCT ON query",
            });
        }
        self.distinct = true;
        self
    }

    #[cfg(feature = "postgres")]
    pub(crate) fn with_distinct_on<T>(mut self, expr: impl IntoExpr<T>) -> Self {
        if self.distinct {
            self.errors.push(QueryError::InvalidModifier {
                modifier: "distinct on",
                terminal: "a DISTINCT query",
            });
        }
        self.distinct_on.push(expr.into_expr().node);
        self
    }

    #[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
    pub(crate) fn with_lock(mut self, mode: LockMode) -> Self {
        self.lock = Some(mode);
        self
    }

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    pub(crate) fn with_lock_wait(mut self, wait: LockWait) -> Self {
        if self.lock.is_none() {
            self.errors.push(QueryError::InvalidLock {
                reason: "a wait modifier requires a row lock",
            });
        }
        self.lock_wait = Some(wait);
        self
    }

    /// Binds a runtime value for a `var(...)`.
    pub fn bind<T>(mut self, var: &Var<T>, value: T) -> Self
    where
        T: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        match self.binds.entry(var.data.id) {
            std::collections::hash_map::Entry::Occupied(_) => {
                let name = var.name().unwrap_or("anonymous var");
                self.errors.push(QueryError::BindError(format!(
                    "duplicate binding for '{}'",
                    name
                )));
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(ArgValue::new(value));
            }
        }
        self
    }

    /// Adds a CTE definition to this query scope.
    pub fn with<T>(mut self, cte: &Cte<T>) -> Self
    where
        T: Projectable,
    {
        self.ctes.push(cte.as_source());
        self
    }

    pub(super) fn cte<T>(self) -> Cte<T>
    where
        T: Record + Projectable + 'static,
    {
        self.cte_as::<T>(&generated_source_name::<T>("cte"))
    }

    pub(super) fn cte_as<T>(self, name: &str) -> Cte<T>
    where
        T: Record + Projectable + 'static,
    {
        self.cte_as_slice::<T>(name, None)
    }

    pub(super) fn cte_as_slice<T>(mut self, name: &str, slice: Option<(usize, usize)>) -> Cte<T>
    where
        T: Record + Projectable + 'static,
    {
        let source = self.compose_select_source::<T>(name, slice);
        Self::finish_cte(CteData {
            name: Arc::from(name),
            columns: source.columns.into(),
            body: CteBody::Select(CteSelect {
                scope: self,
                model: source.model,
                slice: source.slice,
            }),
        })
    }

    /// Builds both branches while keeping the recursive source independent of its definition.
    pub(super) fn recursive_cte_as<T, U>(
        mut self,
        name: &str,
        step: impl FnOnce(&RecursiveCteRef<T>) -> Self,
    ) -> Cte<T>
    where
        T: Projectable + 'static,
        U: Record + 'static,
    {
        let anchor = self.compose_select_source::<T>(name, None);
        let name: Arc<str> = Arc::from(name);
        let columns: Arc<[String]> = anchor.columns.into();
        let source = CteSource {
            data: Arc::new(CteData {
                name: name.clone(),
                columns: columns.clone(),
                body: CteBody::SelfReference,
            }),
        };
        let previous = RecursiveCteRef {
            columns: T::projected_columns(ProjectionSource::new(Source::Cte(source.clone()))),
            source,
        };
        self.validate_recursive_branch(&anchor.model, &name, false);
        let mut step = step(&previous);
        let select = step.compose_recursive_step::<U>(&previous.source);
        step.validate_recursive_branch(&select.model, &name, true);
        if select.columns.as_slice() != columns.as_ref() {
            step.errors.push(QueryError::InvalidProjection(format!(
                "recursive CTE '{}' step must emit {:?} in order, got {:?}",
                name, columns, select.columns
            )));
        }
        Self::finish_cte(CteData {
            name,
            columns,
            body: CteBody::Recursive {
                anchor: CteSelect {
                    scope: self,
                    model: anchor.model,
                    slice: None,
                },
                step: Box::new(CteSelect {
                    scope: step,
                    model: select.model,
                    slice: None,
                }),
            },
        })
    }

    fn finish_cte<T: Projectable>(data: CteData) -> Cte<T> {
        let data = Arc::new(data);
        let cte_source = CteSource { data: data.clone() };
        let columns = T::projected_columns(ProjectionSource::new(Source::Cte(cte_source)));
        Cte {
            data,
            columns,
            _marker: PhantomData,
        }
    }

    pub(super) fn subquery<T>(self) -> Subquery<T>
    where
        T: Record + Projectable + 'static,
    {
        self.subquery_as::<T>(&generated_source_name::<T>("subquery"))
    }

    pub(super) fn subquery_as<T>(self, name: &str) -> Subquery<T>
    where
        T: Record + Projectable + 'static,
    {
        self.subquery_as_slice::<T>(name, None)
    }

    pub(super) fn subquery_as_slice<T>(
        mut self,
        name: &str,
        slice: Option<(usize, usize)>,
    ) -> Subquery<T>
    where
        T: Record + Projectable + 'static,
    {
        let source = self.compose_select_source::<T>(name, slice);
        let data = Arc::new(SubqueryData {
            name: Arc::from(name),
            scope: self,
            model: source.model,
            slice: source.slice,
            columns: source.columns,
        });
        let subquery_source = SubquerySource { data: data.clone() };
        let columns = T::projected_columns(super::source::ProjectionSource::new(Source::Subquery(
            subquery_source,
        )));
        Subquery {
            data,
            columns,
            _marker: PhantomData,
        }
    }

    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    pub(crate) fn into_returning<R>(self) -> ReturningScope<R>
    where
        R: Record,
    {
        ReturningScope {
            scope: self,
            _marker: PhantomData,
        }
    }
}

impl<R> ReturningScope<R> {
    /// Attaches one typed table, CTE, or subquery to a returning mutation.
    pub(crate) fn with_mutation_source<S>(mut self, source: S) -> Self
    where
        S: IntoTableSource,
    {
        self.scope = self.scope.with_mutation_source(source);
        self
    }
}

impl<R> ReturningScope<R>
where
    R: Record + 'static,
{
    fn model(&self, dialect: Dialect) -> Result<SelectModel, QueryError> {
        validate_returning_supported(dialect)?;
        let model = SelectModel::new::<R>(&self.scope.source)?;
        validate_returning_projection(&model)?;
        validate_output_assignments(
            &self.scope.output_assignments,
            &model.columns,
            TypeId::of::<R>(),
            type_name::<R>(),
        )?;
        Ok(model)
    }

    /// Adds computed expressions to the `RETURNING` projection.
    pub fn set<V>(mut self, target: impl IntoOutputTarget<V>, expr: impl IntoExpr<V>) -> Self
    where
        R: super::output::HasOutputCols,
    {
        self.scope
            .output_assignments
            .push(select_assignment(target, expr));
        self
    }

    pub(super) fn plan_insert<W>(
        &self,
        row: &W,
        dialect: Dialect,
    ) -> Result<(QueryPlan, Arguments<'static>), QueryError>
    where
        W: WriteInput,
    {
        let model = self.model(dialect)?;
        self.scope.plan_insert_returning(row, dialect, &model)
    }

    pub(super) fn plan_insert_shape<W>(
        &self,
        row: &W,
        dialect: Dialect,
    ) -> Result<QueryPlan, QueryError>
    where
        W: WriteInput,
    {
        let model = self.model(dialect)?;
        self.scope.plan_insert_returning_shape(row, dialect, &model)
    }

    pub(super) fn plan_update<W>(
        &self,
        row: &W,
        dialect: Dialect,
    ) -> Result<(QueryPlan, Arguments<'static>), QueryError>
    where
        W: WriteInput,
    {
        let model = self.model(dialect)?;
        self.scope.plan_update_returning(row, dialect, &model)
    }

    pub(super) fn plan_update_shape<W>(
        &self,
        row: &W,
        dialect: Dialect,
    ) -> Result<QueryPlan, QueryError>
    where
        W: WriteInput,
    {
        let model = self.model(dialect)?;
        self.scope.plan_update_returning_shape(row, dialect, &model)
    }

    pub(super) fn plan_delete(&self, dialect: Dialect) -> Result<QueryPlan, QueryError> {
        let model = self.model(dialect)?;
        self.scope.plan_delete_returning(dialect, &model)
    }

    pub(super) fn plan_batch_insert_mode<T>(
        &self,
        rows: &[T],
        mode: &BatchInsertMode,
        dialect: Dialect,
    ) -> Result<(QueryPlan, Arguments<'static>), QueryError>
    where
        T: Record + 'static,
    {
        let model = self.model(dialect)?;
        self.scope
            .plan_batch_insert_mode_with_args(rows, dialect, mode, Some(&model))
    }

    pub(super) fn plan_batch_insert_shape<T>(
        &self,
        row_count: usize,
        mode: &BatchInsertMode,
        dialect: Dialect,
    ) -> Result<QueryPlan, QueryError>
    where
        T: Record + 'static,
    {
        let model = self.model(dialect)?;
        self.scope
            .plan_batch_insert_mode::<T>(row_count, dialect, mode, Some(&model))
    }

    pub(super) fn plan_batch_update<T>(
        &self,
        rows: &[T],
        update_columns: &[super::expr::ColumnRef],
        dialect: Dialect,
    ) -> Result<(QueryPlan, Arguments<'static>), QueryError>
    where
        T: Model + 'static,
    {
        let model = self.model(dialect)?;
        self.scope
            .plan_batch_update_with_args(rows, update_columns, dialect, Some(&model))
    }

    pub(super) fn plan_batch_update_shape<T>(
        &self,
        rows: &[T],
        update_columns: &[super::expr::ColumnRef],
        dialect: Dialect,
    ) -> Result<QueryPlan, QueryError>
    where
        T: Model + 'static,
    {
        let model = self.model(dialect)?;
        self.scope
            .plan_batch_update(rows, update_columns, dialect, Some(&model))
    }

    #[cfg(feature = "postgres")]
    pub(super) fn plan_batch_unnest<T>(
        &self,
        rows: &[T],
        mode: &BatchInsertMode,
        dialect: Dialect,
    ) -> Result<(QueryPlan, Arguments<'static>), QueryError>
    where
        T: crate::BatchRecord + 'static,
        T::BatchColumns: crate::backend::PgBatchColumns,
    {
        let model = self.model(dialect)?;
        self.scope
            .plan_batch_unnest_with_args(rows, dialect, mode, Some(&model))
    }

    #[cfg(feature = "postgres")]
    pub(super) fn plan_batch_unnest_shape<T>(
        &self,
        row_count: usize,
        mode: &BatchInsertMode,
        dialect: Dialect,
    ) -> Result<QueryPlan, QueryError>
    where
        T: crate::BatchRecord + 'static,
        T::BatchColumns: crate::backend::PgBatchColumns,
    {
        let model = self.model(dialect)?;
        self.scope
            .plan_batch_unnest::<T>(row_count, dialect, mode, Some(&model))
    }
}
