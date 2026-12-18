use std::error::Error as StdError;

use mool as db;

/// Verifies Mool consumes pool options while retaining SQLx transport options.
#[test]
fn database_url_preserves_transport_options() {
    let config = db::DbConf::from_url(
        "postgres://localhost/mool?sslmode=require&max=20&min=2&lazy=true&acquire_ms=5000",
    )
    .expect("valid pool URL");

    assert_eq!(config.max_connections, 20);
    assert_eq!(config.min_connections, 2);
    assert!(config.lazy);
    assert_eq!(config.acquire_timeout_ms, Some(5000));
    assert_eq!(config.url, "postgres://localhost/mool?sslmode=require");
}

/// Verifies malformed pool options return configuration errors instead of defaults.
#[test]
fn database_url_rejects_invalid_pool_options() {
    let invalid_max = db::DbConf::from_url("postgres://localhost/mool?max=many")
        .expect_err("invalid max must fail");
    let invalid_range = db::DbConf::from_url("postgres://localhost/mool?min=5&max=2")
        .expect_err("invalid pool range must fail");

    #[cfg(mool_has_backend)]
    {
        assert_eq!(invalid_max.code(), "configuration_error");
        assert_eq!(invalid_range.code(), "configuration_error");
        assert!(
            invalid_max
                .to_string()
                .contains("invalid database configuration")
        );
    }
    #[cfg(not(mool_has_backend))]
    {
        assert_eq!(invalid_max.code(), "sqlx_error");
        assert_eq!(invalid_range.code(), "sqlx_error");
    }
    assert!(invalid_max.source().is_some_and(|source| {
        source
            .to_string()
            .contains("max must be an unsigned integer")
    }));
}

/// Verifies the selected backend supplies a matching default URL scheme.
#[test]
fn selected_backend_default_url_matches_transport() {
    let config = db::DbConf::default();
    assert_eq!(config.acquire_timeout_ms, None);

    #[cfg(feature = "sqlite")]
    assert!(config.url.starts_with("sqlite:"));
    #[cfg(feature = "postgres")]
    assert!(config.url.starts_with("postgres:"));
    #[cfg(any(feature = "mysql", feature = "mariadb"))]
    assert!(config.url.starts_with("mysql:"));
}

/// Keeps existing structured configs valid and makes the timeout round-trip.
#[test]
fn acquisition_timeout_round_trips_through_serde() {
    let mut config: db::DbConf = serde_json::from_str(
        r#"{"url":"sqlite::memory:","min_connections":0,"max_connections":1,"lazy":true}"#,
    )
    .expect("existing config without an acquisition timeout");
    assert_eq!(config.acquire_timeout_ms, None);

    config.acquire_timeout_ms = Some(250);
    let json = serde_json::to_value(&config).expect("serialize database configuration");
    let decoded: db::DbConf = serde_json::from_value(json).expect("deserialize configuration");
    assert_eq!(decoded.acquire_timeout_ms, Some(250));
}

/// Rejects invalid URL timeouts before handing a URL to SQLx.
#[test]
fn database_url_rejects_invalid_acquisition_timeouts() {
    for value in ["", "0", "-1", "1.5", "18446744073709551616"] {
        let url = format!("sqlite::memory:?acquire_ms={value}");
        let error = db::DbConf::from_url(&url).expect_err("invalid acquisition timeout");
        assert_eq!(error.code(), "configuration_error");
    }
}

/// Verifies idle and lifetime options are validated, removed from URLs, and serialized.
#[test]
fn pool_duration_options_round_trip() {
    let conf = db::DbConf::from_url(
        "postgres://localhost/mool?application_name=test&idle_ms=50&lifetime_ms=200&idle_ms=100",
    )
    .expect("valid pool durations");
    assert_eq!(conf.url, "postgres://localhost/mool?application_name=test");
    let encoded = serde_json::to_value(conf).expect("serialize pool config");
    let decoded: db::DbConf = serde_json::from_value(encoded).expect("deserialize pool config");
    assert_eq!(decoded.idle_timeout_ms, Some(100));
    assert_eq!(decoded.max_lifetime_ms, Some(200));
    assert_eq!(db::DbConf::default().idle_timeout_ms, None);
    assert_eq!(db::DbConf::default().max_lifetime_ms, None);
    for key in ["idle_ms", "lifetime_ms"] {
        for value in ["0", "bad", "-1", "18446744073709551616"] {
            assert!(db::DbConf::from_url(&format!("sqlite::memory:?{key}={value}")).is_err());
        }
    }
}

/// Verifies the selected idle and lifetime values reach SQLx with field precedence.
#[cfg(feature = "sqlite")]
#[tokio::test]
async fn pool_applies_idle_and_lifetime_options() {
    use std::time::Duration;

    let mut conf = db::DbConf {
        url: "sqlite::memory:?idle_ms=80&lifetime_ms=200".into(),
        idle_timeout_ms: Some(40),
        ..Default::default()
    };
    for lazy in [true, false] {
        conf.lazy = lazy;
        let pool = db::DbPool::from_conf(&conf).await.expect("configured pool");
        assert_eq!(
            pool.as_sqlx().options().get_idle_timeout(),
            Some(Duration::from_millis(40))
        );
        assert_eq!(
            pool.as_sqlx().options().get_max_lifetime(),
            Some(Duration::from_millis(200))
        );
    }
    conf.max_lifetime_ms = Some(0);
    assert!(db::DbPool::from_conf(&conf).await.is_err());
}

/// Raw URLs and structured settings resolve to the configured SQLx acquisition timeout.
#[cfg(feature = "sqlite")]
#[tokio::test]
async fn pool_applies_acquisition_timeout_with_structured_precedence() {
    use std::time::Duration;

    let mut config = db::DbConf {
        url: "sqlite::memory:?cache=shared&acquire_ms=250".into(),
        ..Default::default()
    };
    for (explicit, expected) in [(None, 250), (Some(100), 100)] {
        config.acquire_timeout_ms = explicit;
        let pool = db::DbPool::from_conf(&config)
            .await
            .expect("configured pool");
        assert_eq!(
            pool.as_sqlx().options().get_acquire_timeout(),
            Duration::from_millis(expected),
        );
    }
    config.acquire_timeout_ms = Some(0);
    let error = db::DbPool::from_conf(&config)
        .await
        .expect_err("zero structured timeout must be rejected");
    assert_eq!(error.code(), "configuration_error");
}
