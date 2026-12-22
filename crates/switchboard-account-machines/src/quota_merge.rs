use switchboard_account_contracts::{ProfileQuotaHealth, QuotaUpdateKind, QuotaWindow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountHealthEffect {
    RefreshRateLimits,
}

pub(crate) fn exhausted(window: Option<QuotaWindow>) -> bool {
    window.is_some_and(|w| w.used_percent() == 100)
}

// A missing window or bucket cannot clear a previously observed exhaustion.
// Providers without a second window need not invent one to attest recovery.
fn confirms_recovery(old: &ProfileQuotaHealth, read: &ProfileQuotaHealth) -> bool {
    read.ordinary_usage_allowed == Some(true)
        && read.spend_control_reached == Some(false)
        && read.rate_limit_reached_type.is_none()
        && !exhausted(read.primary)
        && !exhausted(read.secondary)
        && (!exhausted(old.primary) || read.primary.is_some())
        && (!exhausted(old.secondary) || read.secondary.is_some())
        && read.buckets.values().all(|b| {
            !b.exhausted() && (b.used_percent().is_some() || b.remaining_percent().is_some())
        })
        && old
            .buckets
            .iter()
            .all(|(key, b)| !b.exhausted() || read.buckets.contains_key(key))
}

/// Only a coherent full read releases a block. Sparse notifications can add
/// blocks immediately, but a recovery hint must be confirmed by the adapter.
pub fn merge_quota_health(
    current: Option<&ProfileQuotaHealth>,
    incoming: &ProfileQuotaHealth,
    kind: QuotaUpdateKind,
) -> (ProfileQuotaHealth, Vec<AccountHealthEffect>) {
    let Some(old) = current else {
        return (incoming.clone(), vec![]);
    };
    if incoming.observed_at_ms < old.observed_at_ms {
        return (old.clone(), vec![]);
    }
    let sparse = kind == QuotaUpdateKind::SparseIncremental;
    if !sparse && confirms_recovery(old, incoming) {
        return (incoming.clone(), vec![]);
    }

    let mut merged = incoming.clone();
    let mut refresh = false;
    if old.ordinary_usage_allowed == Some(false) {
        refresh |= incoming.ordinary_usage_allowed == Some(true);
        merged.ordinary_usage_allowed = Some(false);
    }
    if old.spend_control_reached == Some(true) {
        refresh |= incoming.spend_control_reached == Some(false);
        merged.spend_control_reached = Some(true);
    }
    if old.rate_limit_reached_type.is_some() && incoming.rate_limit_reached_type.is_none() {
        refresh = true;
        merged.rate_limit_reached_type = old.rate_limit_reached_type;
    }
    for (previous, next) in [
        (old.primary, &mut merged.primary),
        (old.secondary, &mut merged.secondary),
    ] {
        if exhausted(previous) && !exhausted(*next) {
            refresh |= next.is_some();
            *next = previous;
        } else if sparse && next.is_none() {
            *next = previous;
        }
    }
    for (key, previous) in &old.buckets {
        let next = merged.buckets.get(key);
        if previous.exhausted() && !next.is_some_and(|b| b.exhausted()) {
            refresh |= next.is_some();
            merged.buckets.insert(key.clone(), previous.clone());
        } else if sparse && next.is_none() {
            merged.buckets.insert(key.clone(), previous.clone());
        }
    }
    if sparse {
        merged.ordinary_usage_allowed =
            merged.ordinary_usage_allowed.or(old.ordinary_usage_allowed);
        merged.spend_control_reached = merged.spend_control_reached.or(old.spend_control_reached);
        merged.credits_unlimited = merged.credits_unlimited.or(old.credits_unlimited);
    }
    let effects = if sparse && refresh {
        vec![AccountHealthEffect::RefreshRateLimits]
    } else {
        vec![]
    };
    (merged, effects)
}

#[cfg(test)]
#[path = "quota_merge_test.rs"]
mod tests;
