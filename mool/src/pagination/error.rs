//! Backend-independent pagination failures.

/// Invalid or unrepresentable numbered pagination input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PaginationError {
    /// A pageable input did not supply a page number.
    #[error("pagination input is missing a page number")]
    MissingPageNumber,
    /// A pageable input did not supply a page size.
    #[error("pagination input is missing a page size")]
    MissingPageSize,
    /// Strict pagination requires page numbers to start at one.
    #[error("page must be at least 1")]
    ZeroPage,
    /// The supplied size is outside the endpoint's inclusive bounds.
    #[error("per_page {per_page} must be between 1 and {max}")]
    PageSizeOutOfRange { per_page: usize, max: usize },
    /// The supplied page and size exceed the endpoint's maximum offset.
    #[error("pagination offset {offset} exceeds the maximum {max}")]
    OffsetLimitExceeded { offset: usize, max: usize },
    /// The requested limit or offset exceeds the supported range.
    #[error("pagination is out of range for page {page} and per_page {per_page}")]
    OutOfRange {
        /// Requested one-indexed page.
        page: usize,
        /// Requested page size.
        per_page: usize,
    },
}
