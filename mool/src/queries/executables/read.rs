//! Read-row executable implementations.

use crate::commons::{Arguments, Row};
use crate::executor::{DbError, DbSession};
use crate::interfaces::Record;
use crate::placeholders::Dialect;

use super::super::binds::statement_from_plan;
use super::super::expr::IntoExpr;
use super::super::handles::Var;
use super::super::output::{HasOutputCols, IntoOutputTarget, select_assignment};
use super::super::plan::QueryPlan;
use super::super::set::{Set, SetOp};
use super::super::source::{Cte, RecursiveCteRef, Subquery};
use super::super::traits::Projectable;
use super::{All, First, One, Slice};
use crate::QueryError;

impl<T> All<T>
where
    T: Record + 'static,
{
    /// Binds a runtime value after selecting this read terminal.
    pub fn bind<V>(mut self, var: &Var<V>, value: V) -> Self
    where
        V: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        self.scope = self.scope.bind(var, value);
        self
    }

    /// Assigns a typed expression to a selected output field.
    pub fn set<V>(mut self, target: impl IntoOutputTarget<V>, expr: impl IntoExpr<V>) -> Self
    where
        T: HasOutputCols,
    {
        self.scope
            .output_assignments
            .push(select_assignment(target, expr));
        self
    }

    /// Renders SQL and parameter metadata without executing the query.
    pub fn plan(&self) -> Result<QueryPlan, QueryError> {
        self.scope.plan_all::<T>(Dialect::active())
    }

    /// Combines this query with another query using `UNION`.
    pub fn union(self, rhs: All<T>) -> Set<T> {
        Set::new(self.scope, rhs.scope, SetOp::Union)
    }

    /// Combines this query with another query using `UNION ALL`.
    pub fn union_all(self, rhs: All<T>) -> Set<T> {
        Set::new(self.scope, rhs.scope, SetOp::UnionAll)
    }

    /// Combines this query with another query using `EXCEPT`.
    pub fn except(self, rhs: All<T>) -> Set<T> {
        Set::new(self.scope, rhs.scope, SetOp::Except)
    }

    /// Converts this select executable into a CTE source.
    pub fn cte(self) -> Cte<T>
    where
        T: Projectable + 'static,
    {
        self.scope.cte::<T>()
    }

    /// Converts this select executable into a named CTE source.
    #[doc(hidden)]
    pub fn cte_as(self, name: &str) -> Cte<T>
    where
        T: Projectable + 'static,
    {
        self.scope.cte_as::<T>(name)
    }

    /// Defines a read-only recursive CTE with a generated name.
    ///
    /// The step must read from the supplied source and return the same ordered
    /// SQL columns as the anchor. The two queries are combined with UNION ALL.
    /// Use a step predicate to bound recursion when needed.
    pub fn recursive_cte<U>(self, step: impl FnOnce(&RecursiveCteRef<T>) -> All<U>) -> Cte<T>
    where
        T: Projectable,
        U: Record + 'static,
    {
        let name = super::super::validate::generated_source_name::<T>("cte");
        self.recursive_cte_as(&name, step)
    }

    /// Defines a named read-only recursive CTE.
    ///
    /// Invalid names, output shapes, and recursive steps fail at planning or
    /// execution. The step's self-reference is already in scope.
    pub fn recursive_cte_as<U>(
        self,
        name: &str,
        step: impl FnOnce(&RecursiveCteRef<T>) -> All<U>,
    ) -> Cte<T>
    where
        T: Projectable,
        U: Record + 'static,
    {
        self.scope
            .recursive_cte_as::<T, U>(name, |previous| step(previous).scope)
    }

    /// Converts this select executable into a subquery source.
    pub fn subquery(self) -> Subquery<T>
    where
        T: Projectable + 'static,
    {
        self.scope.subquery::<T>()
    }

    /// Converts this select executable into a named subquery source.
    #[doc(hidden)]
    pub fn subquery_as(self, name: &str) -> Subquery<T>
    where
        T: Projectable + 'static,
    {
        self.scope.subquery_as::<T>(name)
    }

    /// Executes this query against a database session.
    pub async fn exec<S>(self, session: &mut S) -> Result<Vec<T>, DbError>
    where
        T: for<'r> sqlx::FromRow<'r, Row> + Send + Unpin + 'static,
        S: DbSession,
    {
        let stmt = statement_from_plan(self.plan()?, Arguments::default())?;
        session.fetch_all(stmt).await
    }
}

impl<T> One<T>
where
    T: Record + 'static,
{
    /// Binds a runtime value after selecting this read terminal.
    pub fn bind<V>(mut self, var: &Var<V>, value: V) -> Self
    where
        V: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        self.scope = self.scope.bind(var, value);
        self
    }

    /// Assigns a typed expression to a selected output field.
    pub fn set<V>(mut self, target: impl IntoOutputTarget<V>, expr: impl IntoExpr<V>) -> Self
    where
        T: HasOutputCols,
    {
        self.scope
            .output_assignments
            .push(select_assignment(target, expr));
        self
    }

    /// Renders SQL and parameter metadata without executing the query.
    pub fn plan(&self) -> Result<QueryPlan, QueryError> {
        self.scope.plan_one::<T>(Dialect::active())
    }

    /// Executes this query and requires exactly one row.
    pub async fn exec<S>(self, session: &mut S) -> Result<T, DbError>
    where
        T: for<'r> sqlx::FromRow<'r, Row> + Send + Unpin + 'static,
        S: DbSession,
    {
        let stmt = statement_from_plan(self.plan()?, Arguments::default())?;
        let rows = session.fetch_all(stmt).await?;
        exactly_one(rows)
    }
}

fn exactly_one<T>(rows: Vec<T>) -> Result<T, DbError> {
    let mut rows = rows.into_iter();
    let Some(row) = rows.next() else {
        return Err(DbError::DoesNotExist);
    };
    if rows.next().is_some() {
        return Err(DbError::MultipleObjects);
    }
    Ok(row)
}

impl<T> First<T>
where
    T: Record + 'static,
{
    /// Binds a runtime value after selecting this read terminal.
    pub fn bind<V>(mut self, var: &Var<V>, value: V) -> Self
    where
        V: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        self.scope = self.scope.bind(var, value);
        self
    }

    /// Assigns a typed expression to a selected output field.
    pub fn set<V>(mut self, target: impl IntoOutputTarget<V>, expr: impl IntoExpr<V>) -> Self
    where
        T: HasOutputCols,
    {
        self.scope
            .output_assignments
            .push(select_assignment(target, expr));
        self
    }

    /// Renders SQL and parameter metadata without executing the query.
    pub fn plan(&self) -> Result<QueryPlan, QueryError> {
        self.scope.plan_first::<T>(Dialect::active())
    }

    /// Executes this query and returns the first row, if any.
    pub async fn exec<S>(self, session: &mut S) -> Result<Option<T>, DbError>
    where
        T: for<'r> sqlx::FromRow<'r, Row> + Send + Unpin + 'static,
        S: DbSession,
    {
        let stmt = statement_from_plan(self.plan()?, Arguments::default())?;
        session.fetch_optional(stmt).await
    }
}

impl<T> Slice<T>
where
    T: Record + 'static,
{
    /// Binds a runtime value after selecting this read terminal.
    pub fn bind<V>(mut self, var: &Var<V>, value: V) -> Self
    where
        V: Clone
            + for<'q> sqlx::Encode<'q, crate::commons::Database>
            + sqlx::Type<crate::commons::Database>
            + Send
            + Sync
            + 'static,
    {
        self.scope = self.scope.bind(var, value);
        self
    }

    /// Assigns a typed expression to a selected output field.
    pub fn set<V>(mut self, target: impl IntoOutputTarget<V>, expr: impl IntoExpr<V>) -> Self
    where
        T: HasOutputCols,
    {
        self.scope
            .output_assignments
            .push(select_assignment(target, expr));
        self
    }

    /// Renders SQL and parameter metadata without executing the query.
    pub fn plan(&self) -> Result<QueryPlan, QueryError> {
        self.scope
            .plan_slice::<T>(self.offset, self.count, Dialect::active())
    }

    /// Converts this limited select executable into a CTE source.
    pub fn cte(self) -> Cte<T>
    where
        T: Projectable + 'static,
    {
        self.scope.cte_as_slice::<T>(
            &super::super::validate::generated_source_name::<T>("cte"),
            Some((self.offset, self.count)),
        )
    }

    /// Converts this limited select executable into a subquery source.
    pub fn subquery(self) -> Subquery<T>
    where
        T: Projectable,
    {
        self.scope.subquery_as_slice::<T>(
            &super::super::validate::generated_source_name::<T>("subquery"),
            Some((self.offset, self.count)),
        )
    }

    /// Executes this limited query against a database session.
    pub async fn exec<S>(self, session: &mut S) -> Result<Vec<T>, DbError>
    where
        T: for<'r> sqlx::FromRow<'r, Row> + Send + Unpin + 'static,
        S: DbSession,
    {
        let stmt = statement_from_plan(self.plan()?, Arguments::default())?;
        session.fetch_all(stmt).await
    }
}
