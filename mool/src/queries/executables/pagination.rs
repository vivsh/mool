//! Paginated read helper built from count and slice executables.

use crate::commons::Arguments;
use crate::commons::Row;
use crate::executor::{DbError, DbSession};
use crate::interfaces::Record;
use crate::pagination::{Page, Pageable, Pagination, PaginationBuilder};
use crate::placeholders::Dialect;

use super::super::binds::statement_from_plan;
use super::super::scope::QueryScope;
use crate::QueryError;

impl QueryScope {
    /// Executes a paginated read by running count and slice queries.
    ///
    /// `Pagination` is one-indexed and normalizes zero values to one.
    pub async fn page<T>(
        self,
        pagination: Pagination,
        session: &mut impl DbSession,
    ) -> Result<Page<T>, DbError>
    where
        T: Record + for<'r> sqlx::FromRow<'r, Row> + Send + Unpin + 'static,
    {
        let pagination = Pagination::new(pagination.page, pagination.per_page);
        let offset = pagination.offset().map_err(QueryError::from)?;
        let count_stmt =
            statement_from_plan(self.plan_count(Dialect::active())?, Arguments::default())?;
        let total = session.fetch_scalar(count_stmt).await?;
        let items = self
            .slice::<T>(offset, pagination.per_page)
            .exec(session)
            .await?;
        Ok(Page::new(
            items,
            total,
            pagination.page,
            pagination.per_page,
        ))
    }

    /// Resolves a typed pagination input and executes a paginated read.
    pub async fn page_with<T>(
        self,
        pageable: &impl Pageable,
        session: &mut impl DbSession,
    ) -> Result<Page<T>, DbError>
    where
        T: Record + for<'r> sqlx::FromRow<'r, Row> + Send + Unpin + 'static,
    {
        let pagination = pageable
            .apply_page(PaginationBuilder::new())
            .build()
            .map_err(QueryError::from)?;
        self.page(pagination, session).await
    }
}
