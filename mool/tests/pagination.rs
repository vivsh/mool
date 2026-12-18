//! Portable pagination contracts, including builds without a database backend.

use mool::prelude::*;
use serde_json::{json, to_value};

/// Request fields are optional and resolve using the caller's policy.
#[test]
fn request_resolution_preserves_defaults_and_caps() {
    let missing: PageParams = serde_json::from_value(json!({})).unwrap();
    assert_eq!(missing.resolve(25, 100), Pagination::new(1, 25));
    let params: PageParams = serde_json::from_value(json!({"page": 3, "per_page": 200})).unwrap();
    assert_eq!(params.resolve(25, 100), Pagination::new(3, 100));
    assert_eq!(
        to_value(params).unwrap(),
        json!({"page": 3, "per_page": 200})
    );
    assert_eq!(missing.resolve(200, 100), Pagination::new(1, 100));
    assert_eq!(missing.resolve(0, 0), Pagination::new(1, 1));
    assert_eq!(
        PageParams {
            page: Some(0),
            per_page: Some(0)
        }
        .resolve(25, 100),
        Pagination::new(1, 1)
    );
}

/// Accepts buffered query integers without accepting negative or malformed input.
#[test]
fn request_parameters_accept_flattened_form_values() {
    let params: PageParams = serde_json::from_value(json!({"page": "2", "per_page": "3"})).unwrap();
    assert_eq!(params.resolve(25, 100), Pagination::new(2, 3));
    assert_eq!(
        serde_json::from_value::<PageParams>(json!({"page": null}))
            .unwrap()
            .page,
        None
    );
    for invalid in [
        json!(-1),
        json!("-1"),
        json!(1.5),
        json!("unknown"),
        json!("999999999999999999999999999999"),
    ] {
        assert!(serde_json::from_value::<PageParams>(json!({"page": invalid})).is_err());
    }
}

/// Both direct and trait-driven pagination use checked, portable bounds.
#[test]
fn checked_bounds_and_pageable_resolution() {
    let pagination = Pagination::new(3, 25);
    assert_eq!(pagination.offset().unwrap(), 50);
    assert_eq!(
        pagination
            .apply_page(PaginationBuilder::new())
            .build()
            .unwrap(),
        pagination
    );
    assert_eq!(
        Pagination {
            page: 0,
            per_page: 0
        }
        .offset()
        .unwrap(),
        0
    );
    assert_eq!(
        PaginationBuilder::new().page(1).build(),
        Err(PaginationError::MissingPageSize)
    );
    assert_eq!(
        PaginationBuilder::new().per_page(1).build(),
        Err(PaginationError::MissingPageNumber)
    );
    assert!(matches!(
        Pagination::new(usize::MAX, 2).offset(),
        Err(PaginationError::OutOfRange { .. })
    ));
    if let Ok(too_large) = usize::try_from(i64::MAX as u64 + 1) {
        assert!(Pagination::new(1, too_large).offset().is_err());
        assert!(Pagination::new(too_large + 1, 1).offset().is_err());
        assert!(
            PaginationBuilder::new()
                .page(1)
                .per_page(too_large)
                .build()
                .is_err()
        );
    }
}

/// The wire envelope and metadata calculation work even on a narrower usize.
#[test]
fn envelope_retains_wire_shape_and_large_totals() {
    let page = Page::new(vec![1, 2], 5, 2, 2).map(|item| item.to_string());
    assert_eq!(
        to_value(page).unwrap(),
        json!({
            "items": ["1", "2"], "total": 5, "page": 2, "per_page": 2, "total_pages": 3
        })
    );
    let large = Page::<()>::new(vec![], i64::from(u32::MAX) + 7, 1, 2);
    assert_eq!(large.total_pages, 2_147_483_651);
    assert_eq!(Page::<()>::new(vec![], 0, 4, 10).total_pages, 0);
    assert_eq!(Page::<()>::new(vec![], 10, 1, 0).total_pages, 0);
}

/// OpenAPI schemas preserve the optional request fields and the canonical response.
#[test]
fn page_schemas_preserve_the_public_contract() {
    let params = to_value(schemars::schema_for!(PageParams)).unwrap();
    assert!(params["properties"]["page"].is_object());
    assert!(params["properties"]["per_page"].is_object());
    assert!(params["required"].is_null());
    let page = to_value(schemars::schema_for!(Page<i64>)).unwrap();
    for name in ["items", "total", "page", "per_page", "total_pages"] {
        assert!(page["properties"][name].is_object());
        assert!(page["required"].as_array().unwrap().contains(&json!(name)));
    }
}
