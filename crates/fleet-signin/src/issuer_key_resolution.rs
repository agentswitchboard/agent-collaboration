//! Issuer-key refresh policy uses only the configured source, never JWT claims.
//!
//! A cold or expired cache fetches. A fresh set without the token's `kid`
//! forces one refresh, but at most once per [`FORCED_REFRESH_COOLDOWN_SECONDS`]
//! after the last fetch attempt, failed or not, so unknown key ids cannot
//! drive fetches even while the source is failing. Every
//! fetch is single-flight: callers that wait while one runs reuse the set it
//! received, and fetch once themselves only if it received none.
use crate::IssuerKeyCache;
use crate::issuer_key_cache::{IssuerKeySet, IssuerVerificationKey};
use fleet_contracts::{IssuerKeyId, IssuerKeysUnavailable};
use fleet_runtime_ports::{Clock, IssuerKeySource};

pub(crate) const FORCED_REFRESH_COOLDOWN_SECONDS: i64 = 30;

pub(crate) async fn resolve_issuer_key<Source: IssuerKeySource>(
    source: &Source,
    cache: &IssuerKeyCache,
    clock: &dyn Clock,
    key_id: &IssuerKeyId,
) -> Result<Option<IssuerVerificationKey>, IssuerKeysUnavailable> {
    let configured = source.configured_source();
    if let Some(keys) = cache.fresh(configured, receipt_time(clock)?)? {
        if let Some(key) = keys.key(key_id) {
            return Ok(Some(key.clone()));
        }
        if !forced_refresh_allowed(cache, configured, clock)? {
            return Ok(None);
        }
    }
    let seen = cache.finished_fetches();
    let _flight = cache.enter_refresh().await;
    if cache.finished_fetches() != seen
        && let Some(keys) = cache.fresh(configured, receipt_time(clock)?)?
    {
        // Another caller fetched while this one waited: use the set it left.
        return Ok(keys.key(key_id).cloned());
    }
    // Nobody fetched meanwhile, or that fetch failed: this caller fetches once.
    let fetched = fetch_keys(source, cache, clock).await;
    cache.finish_fetch();
    // A cold or forced refresh spends the call's one fetch, even on a miss.
    Ok(fetched?.key(key_id).cloned())
}

fn forced_refresh_allowed(
    cache: &IssuerKeyCache,
    configured: &str,
    clock: &dyn Clock,
) -> Result<bool, IssuerKeysUnavailable> {
    let now = receipt_time(clock)?;
    Ok(cache
        .last_fetch_attempt(configured)?
        .is_none_or(|attempted| {
            now.signed_duration_since(attempted).num_milliseconds()
                >= FORCED_REFRESH_COOLDOWN_SECONDS * 1000
        }))
}

async fn fetch_keys<Source: IssuerKeySource>(
    source: &Source,
    cache: &IssuerKeyCache,
    clock: &dyn Clock,
) -> Result<IssuerKeySet, IssuerKeysUnavailable> {
    cache.record_fetch_attempt(source.configured_source(), receipt_time(clock)?)?;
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
