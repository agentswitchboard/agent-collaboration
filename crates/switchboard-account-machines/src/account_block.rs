//! What blocks a profile's ordinary usage, and when that block ends by itself.
use switchboard_account_contracts::{
    ProfileQuotaHealth, QuotaWindow, QuotaWindowKind, RateLimitReachedType,
};

/// Every cause blocking a profile, as one deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountBlock {
    /// Nothing recorded blocks the profile.
    Open,
    /// Every cause names its reset; the last of them ends the block.
    Until(i64),
    /// Some cause names no reset. Only a coherent healthy read ends it.
    Untimed,
}

/// The window kind a windowed limit names. The other limits are the account's own.
pub(crate) fn limited_window(limit: RateLimitReachedType) -> Option<QuotaWindowKind> {
    match limit {
        RateLimitReachedType::ShortWindow => Some(QuotaWindowKind::Short),
        RateLimitReachedType::WeeklyWindow => Some(QuotaWindowKind::Weekly),
        RateLimitReachedType::RollingWindow => Some(QuotaWindowKind::Rolling),
        RateLimitReachedType::SpendLimit
        | RateLimitReachedType::ModelBucket
        | RateLimitReachedType::OrdinaryQuotaReached
        | RateLimitReachedType::UntimedOrdinaryQuota
        | RateLimitReachedType::AccountQuota => None,
    }
}

pub(crate) fn can_use_window_reset(limit: RateLimitReachedType) -> bool {
    limited_window(limit).is_some() || limit == RateLimitReachedType::OrdinaryQuotaReached
}

pub(crate) fn reports_refusal(quota: &ProfileQuotaHealth) -> bool {
    quota.ordinary_usage_allowed == Some(false)
        || quota.spend_control_reached == Some(true)
        || quota.rate_limit_reached_type.is_some()
}

/// The windows that block: used up, or the kind the provider's limit names.
pub(crate) fn blocking_windows(quota: &ProfileQuotaHealth) -> impl Iterator<Item = &QuotaWindow> {
    let limited = quota.rate_limit_reached_type.and_then(limited_window);
    quota
        .windows
        .iter()
        .filter(move |window| window.exhausted() || Some(window.kind) == limited)
}

/// A refusal nothing in the reading puts an end to: no account deadline, and no
/// windowed limit whose blocking windows all name their reset.
pub(crate) fn has_unexplained_refusal(quota: &ProfileQuotaHealth) -> bool {
    if quota.rate_limit_reached_type == Some(RateLimitReachedType::UntimedOrdinaryQuota) {
        return true;
    }
    let window_limit = quota.spend_control_reached != Some(true)
        && quota
            .rate_limit_reached_type
            .is_some_and(can_use_window_reset)
        && blocking_windows(quota).next().is_some()
        && blocking_windows(quota).all(|window| window.resets_at_ms.is_some());
    reports_refusal(quota) && quota.reset_at_ms.is_none() && !window_limit
}

pub(crate) fn account_block(quota: &ProfileQuotaHealth) -> AccountBlock {
    if has_unexplained_refusal(quota) {
        return AccountBlock::Untimed;
    }
    // The account's own deadline counts only while a refusal stands behind it.
    let mut deadline = quota.reset_at_ms.filter(|_| reports_refusal(quota));
    for window in blocking_windows(quota) {
        let Some(resets_at_ms) = window.resets_at_ms else {
            return AccountBlock::Untimed;
        };
        deadline = deadline.max(Some(resets_at_ms));
    }
    deadline.map_or(AccountBlock::Open, AccountBlock::Until)
}
