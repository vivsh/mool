//! Pagination builder used by `Pageable` implementations.

use super::{Pagination, PaginationError};

/// Request-side pagination builder passed to `Pageable` implementations.
///
/// It accumulates page components so validation is deferred until a paginated
/// query terminal resolves the builder.
#[derive(Default)]
pub struct PaginationBuilder {
    page: Option<usize>,
    per_page: Option<usize>,
}

impl PaginationBuilder {
    /// Starts an empty pagination input.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the requested one-indexed page number.
    pub fn page(mut self, page: usize) -> Self {
        self.page = Some(page);
        self
    }

    /// Sets the requested number of rows per page.
    pub fn per_page(mut self, per_page: usize) -> Self {
        self.per_page = Some(per_page);
        self
    }

    /// Resolves complete input and validates its limit and offset.
    pub fn build(self) -> Result<Pagination, PaginationError> {
        let page = self.page.ok_or(PaginationError::MissingPageNumber)?;
        let per_page = self.per_page.ok_or(PaginationError::MissingPageSize)?;
        let pagination = Pagination::new(page, per_page);
        pagination.offset()?;
        Ok(pagination)
    }
}
