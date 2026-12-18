use mool::prelude::*;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

type Bounds = BoundedPage<20, 50, 1_000_000>;

#[derive(Debug, Deserialize, JsonSchema)]
struct ListQuery {
    #[serde(flatten)]
    page: Bounds,
    q: Option<String>,
}

fn resolve(page: &impl Pageable) -> Pagination {
    page.apply_page(PaginationBuilder::new()).build().unwrap()
}

/// Missing inputs use defaults while flattened numeric strings remain composable.
#[test]
fn strict_pagination_defaults_and_flattened_values() {
    let query: ListQuery = serde_json::from_value(json!({})).unwrap();
    assert_eq!(resolve(&query.page), Pagination::new(1, 20));
    let query: ListQuery =
        serde_json::from_value(json!({"page":"50001", "per_page":"20", "q":"note"})).unwrap();
    assert_eq!(resolve(&query.page).offset().unwrap(), 1_000_000);
    assert_eq!(query.q.as_deref(), Some("note"));
    let first: BoundedPage<1, 1, 0> = serde_json::from_value(json!({})).unwrap();
    assert_eq!(resolve(&first).offset().unwrap(), 0);
}

/// Raw bounds are rejected before zero normalization or any SQL planning.
#[test]
fn strict_pagination_rejects_invalid_bounds() {
    for invalid in [
        json!({"page":0}),
        json!({"per_page":0}),
        json!({"per_page":51}),
        json!({"page":-1}),
        json!({"page":1.5}),
        json!({"page":""}),
        json!({"per_page":"x"}),
        json!({"page":50002,"per_page":20}),
        json!({"page":usize::MAX,"per_page":50}),
    ] {
        assert!(
            serde_json::from_value::<ListQuery>(invalid.clone()).is_err(),
            "accepted {invalid}"
        );
    }
    assert!(serde_json::from_str::<ListQuery>(r#"{"page":1,"page":2}"#).is_err());
    assert!(serde_json::from_str::<ListQuery>(r#"{"per_page":1,"per_page":2}"#).is_err());
    assert_eq!(
        Bounds::try_from(PageParams {
            page: Some(0),
            per_page: None
        }),
        Err(PaginationError::ZeroPage)
    );
    assert_eq!(
        Bounds::try_from(PageParams {
            page: None,
            per_page: Some(51)
        }),
        Err(PaginationError::PageSizeOutOfRange {
            per_page: 51,
            max: 50
        })
    );
    assert_eq!(
        Bounds::try_from(PageParams {
            page: Some(50002),
            per_page: None
        }),
        Err(PaginationError::OffsetLimitExceeded {
            offset: 1_000_020,
            max: 1_000_000
        })
    );
}

/// Schema bounds describe the effective policy without making fields required.
#[test]
fn strict_pagination_schema_documents_policy() {
    let schema = serde_json::to_value(schemars::schema_for!(ListQuery)).unwrap();
    assert_eq!(schema["properties"]["page"]["minimum"], 1);
    assert_eq!(schema["properties"]["page"]["default"], 1);
    assert_eq!(schema["properties"]["per_page"]["maximum"], 50);
    assert_eq!(schema["properties"]["per_page"]["default"], 20);
    assert!(
        schema
            .get("required")
            .is_none_or(|required| required.as_array().is_some_and(Vec::is_empty))
    );
    assert_ne!(
        Bounds::schema_name(),
        BoundedPage::<10, 50, 1_000_000>::schema_name()
    );
}
