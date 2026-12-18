//! Request parameters and concrete bounds for numbered pagination.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::fmt;

use super::PaginationError;

/// Optional, unresolved pagination parameters for list requests.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageParams {
    /// Requested one-indexed page, or the first page if omitted.
    #[serde(default, deserialize_with = "optional_index")]
    #[schemars(with = "Option<usize>")]
    pub page: Option<usize>,
    /// Requested page size, or a caller-supplied default if omitted.
    #[serde(default, deserialize_with = "optional_index")]
    #[schemars(with = "Option<usize>")]
    pub per_page: Option<usize>,
}

impl PageParams {
    /// Applies caller-owned defaults and bounds. Offset validation is deferred
    /// until the resolved pagination is used.
    pub fn resolve(self, default_per_page: usize, max_per_page: usize) -> Pagination {
        let max_per_page = max_per_page.max(1);
        let default_per_page = default_per_page.clamp(1, max_per_page);
        Pagination::new(
            self.page.unwrap_or(1),
            self.per_page
                .unwrap_or(default_per_page)
                .clamp(1, max_per_page),
        )
    }
}

/// Flattened form/query DTOs buffer scalar parameters as strings. Accept that
/// representation as well as integers, without changing the numeric schema.
fn optional_index<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    struct IndexVisitor;

    impl<'de> de::Visitor<'de> for IndexVisitor {
        type Value = Option<usize>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an optional nonnegative integer")
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<Self::Value, D::Error> {
            deserializer.deserialize_any(self)
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
            usize::try_from(value).map(Some).map_err(E::custom)
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
            usize::try_from(value).map(Some).map_err(E::custom)
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
            value.parse::<usize>().map(Some).map_err(E::custom)
        }
    }

    if deserializer.is_human_readable() {
        deserializer.deserialize_option(IndexVisitor)
    } else {
        Option::<usize>::deserialize(deserializer)
    }
}

/// One-indexed pagination input for a paginated query terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pagination {
    /// Requested one-indexed page number. Zero is normalized to one.
    pub page: usize,
    /// Requested number of rows per page. Zero is normalized to one.
    pub per_page: usize,
}

impl Pagination {
    /// Constructs one-indexed pagination, normalizing zero values to one.
    pub fn new(page: usize, per_page: usize) -> Self {
        Self {
            page: page.max(1),
            per_page: per_page.max(1),
        }
    }

    /// Returns the zero-indexed offset, rejecting arithmetic overflow and
    /// limits or offsets outside the portable signed 64-bit SQL range.
    pub fn offset(&self) -> Result<usize, PaginationError> {
        let Self { page, per_page } = Self::new(self.page, self.per_page);
        let error = || PaginationError::OutOfRange { page, per_page };
        let offset = (page - 1).checked_mul(per_page).ok_or_else(error)?;
        if i64::try_from(offset).is_err() || i64::try_from(per_page).is_err() {
            return Err(error());
        }
        Ok(offset)
    }
}
