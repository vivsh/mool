//! Strict, endpoint-defined numbered pagination.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, de};
use std::borrow::Cow;

use super::{PageParams, Pageable, Pagination, PaginationBuilder, PaginationError};

/// A pagination request with a fixed default size, maximum size, and maximum offset.
/// Missing values receive defaults; supplied values outside the bounds are rejected.
/// The resolved bounds cannot be mutated after construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundedPage<
    const DEFAULT_PER_PAGE: usize,
    const MAX_PER_PAGE: usize,
    const MAX_OFFSET: usize,
> {
    pagination: Pagination,
}

impl<const DEFAULT: usize, const MAX: usize, const OFFSET: usize>
    BoundedPage<DEFAULT, MAX, OFFSET>
{
    fn assert_policy() {
        const {
            assert!(
                DEFAULT > 0 && DEFAULT <= MAX,
                "invalid bounded page size policy"
            );
            assert!(
                MAX <= i64::MAX as usize,
                "maximum page size exceeds SQL range"
            );
            assert!(
                OFFSET <= i64::MAX as usize,
                "maximum page offset exceeds SQL range"
            );
        }
    }
}

impl<const DEFAULT: usize, const MAX: usize, const OFFSET: usize> TryFrom<PageParams>
    for BoundedPage<DEFAULT, MAX, OFFSET>
{
    type Error = PaginationError;

    fn try_from(params: PageParams) -> Result<Self, Self::Error> {
        Self::assert_policy();
        let page = params.page.unwrap_or(1);
        let per_page = params.per_page.unwrap_or(DEFAULT);
        if page == 0 {
            return Err(PaginationError::ZeroPage);
        }
        if per_page == 0 || per_page > MAX {
            return Err(PaginationError::PageSizeOutOfRange { per_page, max: MAX });
        }
        let pagination = Pagination::new(page, per_page);
        let offset = pagination.offset()?;
        if offset > OFFSET {
            return Err(PaginationError::OffsetLimitExceeded {
                offset,
                max: OFFSET,
            });
        }
        Ok(Self { pagination })
    }
}

impl<'de, const DEFAULT: usize, const MAX: usize, const OFFSET: usize> Deserialize<'de>
    for BoundedPage<DEFAULT, MAX, OFFSET>
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(PageParams::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl<const DEFAULT: usize, const MAX: usize, const OFFSET: usize> Pageable
    for BoundedPage<DEFAULT, MAX, OFFSET>
{
    fn apply_page(&self, page: PaginationBuilder) -> PaginationBuilder {
        self.pagination.apply_page(page)
    }
}

impl<const DEFAULT: usize, const MAX: usize, const OFFSET: usize> JsonSchema
    for BoundedPage<DEFAULT, MAX, OFFSET>
{
    fn schema_name() -> Cow<'static, str> {
        format!("BoundedPage_{DEFAULT}_{MAX}_{OFFSET}").into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        Self::assert_policy();
        json_schema!({
            "type": "object",
            "description": format!("One-indexed pagination. (page - 1) * per_page must not exceed {OFFSET}."),
            "properties": {
                "page": {
                    "type": "integer", "minimum": 1, "maximum": OFFSET.saturating_add(1), "default": 1,
                    "description": format!("One-indexed page, between 1 and {} inclusive, subject to the maximum offset.", OFFSET.saturating_add(1))
                },
                "per_page": {
                    "type": "integer", "minimum": 1, "maximum": MAX, "default": DEFAULT,
                    "description": format!("Page size, between 1 and {MAX} inclusive.")
                }
            }
        })
    }
}
