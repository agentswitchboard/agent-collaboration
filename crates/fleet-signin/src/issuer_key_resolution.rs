//! Issuer-key refresh policy uses only the configured source, never JWT claims.
//!
//! Misses join the current refresh before applying another fetch's cooldown.
//! Without fresh keys, a failed refresh is shared for five seconds. A warm
//! miss or immediately expired response is throttled for thirty seconds.
use crate::IssuerKeyCache;
use crate::issuer_key_cache::{FetchedIssuerKeys, IssuerKeyFetch, IssuerVerificationKey};
use chrono::{DateTime, Utc};
use fleet_contracts::{IssuerKeyId, IssuerKeysUnavailable};
use fleet_runtime_ports::{Clock, IssuerKeySource};

const FORCED_REFRESH_COOLDOWN_MS: i64 = 30_000;
const FAILED_REFRESH_BACKOFF_MS: i64 = 5_000;

pub(crate) async fn resolve_issuer_key<Source: IssuerKeySource>(
    source: &Source,
    cache: &IssuerKeyCache,
    clock: &dyn Clock,
    key_id: &IssuerKeyId,
) -> Result<Option<IssuerVerificationKey>, IssuerKeysUnavailable> {
    let configured = source.configured_source();
    let seen = cache.finished_fetches();
    if let Some(keys) = cache.fresh(configured, receipt_time(clock)?)?
        && let Some(key) = keys.key(key_id)
    {
        return Ok(Some(key.clone()));
    }
    let mut flight = cache.enter_refresh().await;
    let now = receipt_time(clock)?;
    let fresh = cache.fresh(configured, now)?;
    if let Some(last) = flight.as_ref().filter(|last| last.source == configured) {
        let joined = cache.finished_fetches() != seen;
        let cooling_down = elapsed_ms(now, last.started_at) < FORCED_REFRESH_COOLDOWN_MS;
        if let Some(keys) = fresh.as_ref()
            && (joined || cooling_down || keys.key(key_id).is_some())
        {
            return Ok(keys.key(key_id).cloned());
        }
        if fresh.is_none() {
            match &last.outcome {
                Some((_, Ok(FetchedIssuerKeys::ImmediateExpiry(keys)))) if joined => {
                    return Ok(keys.key(key_id).cloned());
                }
                Some((settled, Ok(FetchedIssuerKeys::ImmediateExpiry(_))))
                    if elapsed_ms(now, *settled) < FORCED_REFRESH_COOLDOWN_MS =>
                {
                    return Err(IssuerKeysUnavailable::RefreshThrottled);
                }
                Some((settled, Err(refusal)))
                    if joined || elapsed_ms(now, *settled) < FAILED_REFRESH_BACKOFF_MS =>
                {
                    return Err(*refusal);
                }
                None if elapsed_ms(now, last.started_at) < FAILED_REFRESH_BACKOFF_MS => {
                    return Err(IssuerKeysUnavailable::RefreshThrottled);
                }
                _ => {}
            }
        }
    } else if let Some(keys) = fresh.as_ref()
        && let Some(key) = keys.key(key_id)
    {
        return Ok(Some(key.clone()));
    }

    let attempt = flight.insert(IssuerKeyFetch {
        source: configured.to_owned(),
        started_at: now,
        outcome: None,
    });
    let fetched = fetch_keys(source, cache, clock).await;
    let selected = match &fetched {
        Ok(FetchedIssuerKeys::Retained(keys) | FetchedIssuerKeys::ImmediateExpiry(keys)) => {
            Ok(keys.key(key_id).cloned())
        }
        Err(refusal) => Err(*refusal),
    };
    attempt.outcome = Some((receipt_time(clock)?, fetched));
    cache.finish_fetch();
    selected
}

fn elapsed_ms(now: DateTime<Utc>, then: DateTime<Utc>) -> i64 {
    now.signed_duration_since(then).num_milliseconds()
}

async fn fetch_keys<Source: IssuerKeySource>(
    source: &Source,
    cache: &IssuerKeyCache,
    clock: &dyn Clock,
) -> Result<FetchedIssuerKeys, IssuerKeysUnavailable> {
    let response = source
        .fetch_issuer_keys()
        .await
        .map_err(|reason| IssuerKeysUnavailable::Fetch { reason })?;
    // The TTL starts after the response, on this receiver's injected clock.
    cache.remember(
        source.configured_source().to_owned(),
        response,
        receipt_time(clock)?,
    )
}

fn receipt_time(clock: &dyn Clock) -> Result<chrono::DateTime<chrono::Utc>, IssuerKeysUnavailable> {
    chrono::DateTime::from_timestamp_millis(clock.now().unix_millis())
        .ok_or(IssuerKeysUnavailable::InvalidClock)
}

#[cfg(test)]
#[path = "issuer_key_resolution_test.rs"]
mod tests;
