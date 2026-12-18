//! Shared parsing and validation for Mool's pool durations.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use crate::{DbError, DbOperation};

#[derive(Default)]
pub(crate) struct PoolDurations {
    pub(crate) acquire_ms: Option<u64>,
    pub(crate) idle_ms: Option<u64>,
    pub(crate) lifetime_ms: Option<u64>,
}

const DURATION_KEYS: [&str; 3] = ["acquire_ms", "idle_ms", "lifetime_ms"];

/// Validates a configured timeout before SQLx adds it to a monotonic deadline.
pub(crate) fn pool_duration(key: &str, milliseconds: u64) -> Result<Duration, DbError> {
    let timeout = Duration::from_millis(milliseconds);
    if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
        return Err(configuration_error(&format!(
            "{key} must be positive and fit the platform clock"
        )));
    }
    Ok(timeout)
}

/// Extracts Mool's durations without rewriting other driver URL parameters.
/// The last URL occurrence wins, as with the existing pool options.
pub(crate) fn take_pool_durations(url: &str) -> Result<(Cow<'_, str>, PoolDurations), DbError> {
    let mut durations = PoolDurations::default();
    let (address, fragment) = url.split_once('#').unwrap_or((url, ""));
    let Some((base, query)) = address.split_once('?') else {
        return Ok((Cow::Borrowed(url), durations));
    };

    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let slot = match key.as_ref() {
            "acquire_ms" => &mut durations.acquire_ms,
            "idle_ms" => &mut durations.idle_ms,
            "lifetime_ms" => &mut durations.lifetime_ms,
            _ => continue,
        };
        let value = value
            .parse::<u64>()
            .map_err(|_| configuration_error(&format!("{key} must be an unsigned integer")))?;
        pool_duration(&key, value)?;
        *slot = Some(value);
    }
    if durations.acquire_ms.is_none()
        && durations.idle_ms.is_none()
        && durations.lifetime_ms.is_none()
    {
        return Ok((Cow::Borrowed(url), durations));
    }

    let mut driver_url = String::from(base);
    let mut separator = '?';
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        if url::form_urlencoded::parse(pair.as_bytes())
            .any(|(key, _)| DURATION_KEYS.contains(&key.as_ref()))
        {
            continue;
        }
        driver_url.push(separator);
        driver_url.push_str(pair);
        separator = '&';
    }
    if address.len() != url.len() {
        driver_url.push('#');
        driver_url.push_str(fragment);
    }
    Ok((Cow::Owned(driver_url), durations))
}

pub(crate) fn configuration_error(reason: &str) -> DbError {
    DbError::Configuration {
        operation: DbOperation::Connect,
        source: sqlx::Error::InvalidArgument(reason.to_string()),
    }
}
