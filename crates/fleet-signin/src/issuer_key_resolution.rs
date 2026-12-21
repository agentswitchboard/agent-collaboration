//! Issuer-key refresh policy uses only the configured source, never JWT claims.
//!
//! Misses join the current refresh before applying another fetch's cooldown.
//! A warm miss, a failed refresh without fresh keys, and an interrupted
//! refresh without fresh keys are throttled for thirty seconds.
use crate::IssuerKeyCache;
use crate::issuer_key_cache::{
    FORCED_REFRESH_COOLDOWN_MS, IssuerKeyFetch, IssuerKeySet, IssuerVerificationKey,
};
use chrono::{DateTime, Utc};
use fleet_contracts::{IssuerKeyId, IssuerKeysUnavailable};
use fleet_runtime_ports::{Clock, IssuerKeySource};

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
        // A waiter on a refused publication must not turn a miss into a 401.
        if let Some(Err((
            settled,
            refusal @ (IssuerKeysUnavailable::RegressiveKeySetOrder
            | IssuerKeysUnavailable::ConflictingKeySetAtSameOrder),
        ))) = last.outcome
            && (joined || elapsed_ms(now, settled) < FORCED_REFRESH_COOLDOWN_MS)
        {
            return retained_after_refusal(fresh.as_ref(), key_id, refusal);
        }
        if let Some(keys) = fresh.as_ref()
            && (joined
                || cooling_down
                || !keys.allows_refresh_on_miss()
                || keys.key(key_id).is_some())
        {
            return Ok(keys.key(key_id).cloned());
        }
        if fresh.is_none() {
            match last.outcome {
                Some(Err((settled, refusal)))
                    if joined || elapsed_ms(now, settled) < FORCED_REFRESH_COOLDOWN_MS =>
                {
                    return Err(refusal);
                }
                None if cooling_down => {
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
    attempt.outcome = Some(match &fetched {
        Ok(_) => Ok(()),
        Err(refusal) => Err((receipt_time(clock)?, *refusal)),
    });
    cache.finish_fetch();
    match fetched {
        Ok(keys) => Ok(keys.key(key_id).cloned()),
        Err(reason @ IssuerKeysUnavailable::RegressiveKeySetOrder) => retained_after_refusal(
            cache.fresh(configured, receipt_time(clock)?)?.as_ref(),
            key_id,
            reason,
        ),
        Err(reason) => Err(reason),
    }
}

fn retained_after_refusal(
    fresh: Option<&crate::issuer_key_cache::CachedIssuerKeys>,
    key_id: &IssuerKeyId,
    reason: IssuerKeysUnavailable,
) -> Result<Option<IssuerVerificationKey>, IssuerKeysUnavailable> {
    if reason == IssuerKeysUnavailable::RegressiveKeySetOrder
        && let Some(key) = fresh.and_then(|keys| keys.key(key_id))
    {
        return Ok(Some(key.clone()));
    }
    Err(reason)
}

fn elapsed_ms(now: DateTime<Utc>, then: DateTime<Utc>) -> i64 {
    now.signed_duration_since(then).num_milliseconds()
}

async fn fetch_keys<Source: IssuerKeySource>(
    source: &Source,
    cache: &IssuerKeyCache,
    clock: &dyn Clock,
) -> Result<std::sync::Arc<IssuerKeySet>, IssuerKeysUnavailable> {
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
