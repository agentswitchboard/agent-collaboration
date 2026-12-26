use crate::account_block::{can_use_window_reset, has_unexplained_refusal};
use switchboard_account_contracts::{
    ProfileQuotaHealth, QuotaUpdateKind, QuotaWindow, RateLimitReachedType,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountHealthEffect {
    RefreshRateLimits,
}

fn same_window(a: &QuotaWindow, b: &QuotaWindow) -> bool {
    a.kind == b.kind && a.window_minutes == b.window_minutes
}

/// A missing window or bucket cannot clear a previously observed exhaustion.
/// Providers without a second window need not invent one to attest recovery.
/// The caller checks sample order before using this evidence.
pub fn confirms_recovery(old: &ProfileQuotaHealth, read: &ProfileQuotaHealth) -> bool {
    read.ordinary_usage_allowed == Some(true)
        && read.spend_control_reached == Some(false)
        && read.rate_limit_reached_type.is_none()
        && !read.windows.iter().any(QuotaWindow::exhausted)
        && old
            .windows
            .iter()
            .filter(|w| w.exhausted())
            .all(|previous| read.windows.iter().any(|w| same_window(w, previous)))
        && read.buckets.values().all(|b| {
            !b.exhausted() && (b.used_percent().is_some() || b.remaining_percent().is_some())
        })
        && old
            .buckets
            .iter()
            .all(|(key, b)| !b.exhausted() || read.buckets.contains_key(key))
}

/// Sparse notifications can add blocks. Only a coherent full read clears the
/// recorded refusal. Selection separately evaluates a provider's retry deadline.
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
    let mut merged = incoming.clone();
    merged.credits_in_use = merged.credits_in_use.or(old.credits_in_use);
    if !sparse && confirms_recovery(old, incoming) {
        return (merged, vec![]);
    }

    let workspace_limit = matches!(
        old.rate_limit_reached_type,
        Some(
            RateLimitReachedType::AccountQuota
                | RateLimitReachedType::SpendLimit
                | RateLimitReachedType::ModelBucket
        )
    );
    let replaces_workspace = workspace_limit
        && !sparse
        && incoming.spend_control_reached == Some(false)
        && incoming
            .rate_limit_reached_type
            .is_some_and(can_use_window_reset)
        && !has_unexplained_refusal(incoming);
    // Account deadlines add up: the later one ends the block. A windowed refusal
    // carries its resets on its windows, so its missing account deadline says nothing.
    if !replaces_workspace {
        merged.reset_at_ms = old.reset_at_ms.max(incoming.reset_at_ms);
    }
    let unexplained =
        (!replaces_workspace && has_unexplained_refusal(old)) || has_unexplained_refusal(incoming);
    let mut refresh = old.rate_limit_reached_type
        == Some(RateLimitReachedType::UntimedOrdinaryQuota)
        && incoming.ordinary_usage_allowed == Some(true);
    if old.ordinary_usage_allowed == Some(false) {
        refresh |= incoming.ordinary_usage_allowed == Some(true);
        merged.ordinary_usage_allowed = Some(false);
    }
    if !replaces_workspace && old.spend_control_reached == Some(true) {
        refresh |= incoming.spend_control_reached == Some(false);
        merged.spend_control_reached = Some(true);
    }
    if workspace_limit && !replaces_workspace && incoming.rate_limit_reached_type.is_some() {
        // Incomplete reads cannot turn a workspace restriction into paid usage.
        merged.rate_limit_reached_type = old.rate_limit_reached_type;
    } else if old.rate_limit_reached_type.is_some() && incoming.rate_limit_reached_type.is_none() {
        refresh = true;
        merged.rate_limit_reached_type = old.rate_limit_reached_type;
    }
    // An unexplained refusal never inherits another refusal's account or window reset.
    if unexplained {
        merged.reset_at_ms = None;
        if merged.spend_control_reached != Some(true)
            && merged
                .rate_limit_reached_type
                .is_some_and(can_use_window_reset)
        {
            merged.rate_limit_reached_type = Some(RateLimitReachedType::UntimedOrdinaryQuota);
        }
    }
    for previous in &old.windows {
        let next = merged.windows.iter_mut().find(|w| same_window(previous, w));
        match next {
            Some(window) if previous.exhausted() && !window.exhausted() => {
                *window = *previous;
                refresh = true;
            }
            // A later report's reset is its own: it never dates an undated block.
            Some(window) if previous.exhausted() && previous.resets_at_ms.is_none() => {
                *window = *previous;
            }
            None if sparse || previous.exhausted() => merged.windows.push(*previous),
            Some(_) | None => {}
        }
    }
    merged.windows.sort_by_key(|w| w.window_minutes);
    for (key, previous) in &old.buckets {
        let next = merged.buckets.get(key);
        if previous.exhausted() && !next.is_some_and(|b| b.exhausted()) {
            refresh |= next.is_some();
            merged.buckets.insert(key.clone(), previous.clone());
        } else if (previous.exhausted() && previous.resets_at_ms.is_none())
            || (sparse && next.is_none())
        {
            // Like a window, an undated bucket is never dated by a later report.
            merged.buckets.insert(key.clone(), previous.clone());
        }
    }
    if sparse {
        merged.ordinary_usage_allowed =
            merged.ordinary_usage_allowed.or(old.ordinary_usage_allowed);
        merged.spend_control_reached = merged.spend_control_reached.or(old.spend_control_reached);
        if merged.credits_availability.is_none() && merged.credits_unlimited.is_none() {
            merged
                .credits_availability
                .clone_from(&old.credits_availability);
            merged.credits_unlimited = old.credits_unlimited;
        }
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
