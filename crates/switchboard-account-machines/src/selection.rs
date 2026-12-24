use crate::{BurnDown, QuotaRunRateEstimate, WeightedDeficitSelector, assess_burn_down};
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, CreditUsagePolicy, HarnessAuthMethod, ProfileAdminStatus,
    ProfileExhaustionBreakdown, ProfileIneligibilityReason as Reason, ProfileLabel,
    ProfileLoadSnapshot, ProfileQuotaHealth, QuotaWindowKind, WeeklyQuotaFloorBps,
    WindowExhaustionSummary,
};
use workspace_ids::PersonId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrincipalHealth {
    Authenticated,
    PrincipalMismatch,
    SignedOut,
    ReauthRequired,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionCandidate {
    pub profile_id: AccountProfileId,
    pub harness: AccountHarnessKind,
    pub label: ProfileLabel,
    pub credit_usage_policy: CreditUsagePolicy,
    pub weekly_quota_floor_bps: Option<WeeklyQuotaFloorBps>,
    pub load_snapshot: ProfileLoadSnapshot,
    pub run_rate: BTreeMap<u32, QuotaRunRateEstimate>,
    pub owner_person_id: PersonId,
    pub auth_method: HarnessAuthMethod,
    pub admin_status: ProfileAdminStatus,
    pub principal: PrincipalHealth,
    pub runtime_alive: bool,
    pub cooldown_until_ms: Option<i64>,
    /// The first read failed. A provider with no telemetry leaves this false.
    pub quota_unavailable: bool,
    pub quota: Option<ProfileQuotaHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SelectionError {
    #[error("no healthy profile")]
    NoHealthyProfile {
        per_profile_reasons: BTreeMap<AccountProfileId, Reason>,
        per_profile_breakdowns: Vec<ProfileExhaustionBreakdown>,
        earliest_reset_at_ms: Option<i64>,
        time_until_earliest_reset_ms: Option<i64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("pinned profile is unavailable: {reason:?}")]
pub struct PinnedProfileError {
    pub profile_id: AccountProfileId,
    pub reason: Reason,
}

pub fn acquire_pinned_profile(
    candidate: &SelectionCandidate,
    requester_person_id: PersonId,
) -> Result<AccountProfileId, PinnedProfileError> {
    check_owner(candidate, &requester_person_id).map_err(|reason| PinnedProfileError {
        profile_id: candidate.profile_id,
        reason,
    })?;
    check_runtime(candidate)
}

fn check_owner(
    candidate: &SelectionCandidate,
    requester_person_id: &PersonId,
) -> Result<(), Reason> {
    if &candidate.owner_person_id != requester_person_id {
        return Err(Reason::OwnerMismatch);
    }
    Ok(())
}

fn check_runtime(candidate: &SelectionCandidate) -> Result<AccountProfileId, PinnedProfileError> {
    let profile_id = candidate.profile_id;
    let refuse = |reason| PinnedProfileError { profile_id, reason };
    match candidate.admin_status {
        ProfileAdminStatus::Disabled => return Err(refuse(Reason::Disabled)),
        ProfileAdminStatus::Retired => return Err(refuse(Reason::Retired)),
        ProfileAdminStatus::Enabled | ProfileAdminStatus::Draining => {}
    }
    match candidate.principal {
        PrincipalHealth::PrincipalMismatch => return Err(refuse(Reason::PrincipalMismatch)),
        PrincipalHealth::SignedOut => return Err(refuse(Reason::SignedOut)),
        PrincipalHealth::ReauthRequired => return Err(refuse(Reason::ReauthRequired)),
        PrincipalHealth::Unavailable => return Err(refuse(Reason::AuthUnavailable)),
        PrincipalHealth::Authenticated => {}
    }
    if !candidate.runtime_alive {
        return Err(refuse(Reason::RuntimeUnhealthy));
    }
    Ok(profile_id)
}

pub(crate) fn summary_block(quota: &ProfileQuotaHealth) -> Option<Reason> {
    // Health is provider telemetry, judged at the instant it was observed. The
    // profile floor and the current time apply during selection.
    crate::burn_down::uses_credit_reserve(
        quota,
        None,
        CreditUsagePolicy::Allow,
        quota.observed_at_ms,
    )
    .err()
}

pub fn quota_capacity(
    candidate: &SelectionCandidate,
    now_ms: i64,
    limit_id: Option<&str>,
) -> Result<BurnDown, Reason> {
    assess_burn_down(
        candidate.quota.as_ref(),
        candidate.weekly_quota_floor_bps,
        candidate.credit_usage_policy,
        candidate.load_snapshot,
        &candidate.run_rate,
        limit_id,
        now_ms,
    )
}

/// A weekly floor may block new sessions, but cannot authorize paid usage on a pin.
pub fn pinned_credits_blocked_by_policy(candidate: &SelectionCandidate, now_ms: i64) -> bool {
    pinned_model_credits_blocked(
        candidate,
        now_ms,
        switchboard_account_contracts::PinnedModelLimit::WindowsOnly,
    )
}

pub fn pinned_model_credits_blocked(
    candidate: &SelectionCandidate,
    now_ms: i64,
    limit: switchboard_account_contracts::PinnedModelLimit<'_>,
) -> bool {
    use switchboard_account_contracts::PinnedModelLimit;
    candidate.quota.as_ref().is_some_and(|quota| {
        let in_use = candidate.credit_usage_policy == CreditUsagePolicy::Disallow
            && quota.credits_in_use == Some(true);
        if in_use
            && (quota
                .windows
                .iter()
                .any(|w| w.exhausted() && w.resets_at_ms.is_some_and(|at| at > now_ms))
                || quota.buckets.values().any(|bucket| {
                    let applies = match limit {
                        PinnedModelLimit::WindowsOnly => false,
                        PinnedModelLimit::AnyBucket => true,
                        PinnedModelLimit::Bucket(id) => id == bucket.limit_id,
                    };
                    applies
                        && bucket.exhausted()
                        && bucket.resets_at_ms.is_some_and(|at| at > now_ms)
                }))
        {
            return true;
        }
        crate::burn_down::uses_credit_reserve(quota, None, candidate.credit_usage_policy, now_ms)
            == Err(Reason::CreditsBlockedByPolicy)
    })
}

pub fn evaluate_candidate(
    requested_harness: AccountHarnessKind,
    candidate: &SelectionCandidate,
    requester: &PersonId,
    now_ms: i64,
    limit_id: Option<&str>,
) -> Result<BurnDown, Reason> {
    if candidate.harness != requested_harness {
        return Err(Reason::HarnessMismatch);
    }
    check_owner(candidate, requester)?;
    check_runtime_and_capacity(candidate, now_ms, limit_id)
}

/// A warm turn uses an existing session's durable pin, never a new caller's authority.
pub fn evaluate_pinned_warm(
    candidate: &SelectionCandidate,
    now_ms: i64,
    limit_id: Option<&str>,
) -> Result<BurnDown, Reason> {
    check_runtime_and_capacity(candidate, now_ms, limit_id)
}

fn check_runtime_and_capacity(
    candidate: &SelectionCandidate,
    now_ms: i64,
    limit_id: Option<&str>,
) -> Result<BurnDown, Reason> {
    if candidate.admin_status == ProfileAdminStatus::Draining {
        return Err(Reason::Draining);
    }
    check_runtime(candidate).map_err(|error| error.reason)?;
    if candidate
        .cooldown_until_ms
        .is_some_and(|until| until > now_ms)
    {
        return Err(Reason::CooldownActive);
    }
    if candidate.quota_unavailable {
        return Err(Reason::QuotaUnavailable);
    }
    quota_capacity(candidate, now_ms, limit_id)
}

pub fn time_left(reset: Option<i64>, now_ms: i64) -> Option<i64> {
    reset.map(|at| at.saturating_sub(now_ms).max(0))
}

impl SelectionCandidate {
    pub fn earliest_blocking_reset(&self, limit_id: Option<&str>, now_ms: i64) -> Option<i64> {
        use crate::account_block::{AccountBlock, account_block};
        use crate::burn_down::uses_credit_reserve;

        if self.admin_status != ProfileAdminStatus::Enabled
            || self.principal != PrincipalHealth::Authenticated
            || !self.runtime_alive
            || self.quota_unavailable
        {
            return None;
        }
        let mut ready = self.cooldown_until_ms.unwrap_or(now_ms).max(now_ms);
        let Some(quota) = &self.quota else {
            return (ready > now_ms).then_some(ready);
        };
        if let Some(bucket) = limit_id.and_then(|id| quota.buckets.get(id))
            && bucket.exhausted()
        {
            ready = ready.max(bucket.resets_at_ms?);
        }
        let floor = self.weekly_quota_floor_bps.filter(|f| f.as_bps() > 0);
        if let Some(minimum) = floor {
            let mut active_week = false;
            for week in quota.windows.iter().filter(|w| {
                w.kind == QuotaWindowKind::Weekly && w.resets_at_ms.is_none_or(|at| at > now_ms)
            }) {
                active_week = true;
                if week.remaining_basis_points() <= u32::from(minimum.as_bps()) {
                    ready = ready.max(week.resets_at_ms?);
                }
            }
            if !active_week
                && uses_credit_reserve(quota, floor, self.credit_usage_policy, now_ms)
                    == Err(Reason::BelowWeeklyQuotaFloor)
            {
                return None;
            }
        }
        // Credits can cover ordinary exhaustion, but the weekly window
        // authorizing them may have ended while the other causes cleared.
        if uses_credit_reserve(quota, floor, self.credit_usage_policy, ready).is_err() {
            let AccountBlock::Until(at) = account_block(quota) else {
                return None;
            };
            ready = ready.max(at);
        }
        (ready > now_ms).then_some(ready)
    }

    pub fn window_summaries(&self, now_ms: i64) -> Vec<WindowExhaustionSummary> {
        self.quota
            .iter()
            .flat_map(|q| &q.windows)
            .map(|w| WindowExhaustionSummary {
                kind: w.kind,
                window_minutes: w.window_minutes,
                remaining_bps: w.remaining_basis_points(),
                remaining_percent: u8::try_from(w.remaining_basis_points() / 100).unwrap_or(100),
                resets_at_ms: w.resets_at_ms,
                time_until_reset_ms: time_left(w.resets_at_ms, now_ms),
            })
            .collect()
    }
    fn breakdown(&self, reason: Reason, now_ms: i64) -> ProfileExhaustionBreakdown {
        ProfileExhaustionBreakdown {
            profile_id: self.profile_id,
            label: self.label.clone(),
            owner_person_id: self.owner_person_id.clone(),
            auth_method: self.auth_method,
            reason,
            credit_policy: self.credit_usage_policy,
            credits_summary: self
                .quota
                .as_ref()
                .map(ProfileQuotaHealth::credits_summary)
                .unwrap_or_default(),
            credits_blocked_by_policy: reason == Reason::CreditsBlockedByPolicy,
            weekly_quota_floor_bps: self.weekly_quota_floor_bps,
            windows: self.window_summaries(now_ms),
            load: self.load_snapshot,
        }
    }
}

pub fn select_for_new_session(
    requested_harness: AccountHarnessKind,
    candidates: &[SelectionCandidate],
    requester_person_id: PersonId,
    now_ms: i64,
    limit_id: Option<&str>,
    selector: &mut WeightedDeficitSelector,
) -> Result<AccountProfileId, SelectionError> {
    let mut eligible = BTreeMap::new();
    let mut per_profile_reasons = BTreeMap::new();
    for c in candidates {
        match evaluate_candidate(requested_harness, c, &requester_person_id, now_ms, limit_id) {
            Ok(capacity) => {
                eligible
                    .entry(capacity.tier)
                    .or_insert_with(BTreeMap::new)
                    .insert(c.profile_id, capacity.weight);
            }
            Err(reason) => {
                per_profile_reasons.insert(c.profile_id, reason);
            }
        }
    }
    if let Some(id) = eligible
        .values()
        .next()
        .and_then(|pool| selector.select(pool))
    {
        return Ok(id);
    }
    Err(SelectionError::exhausted(
        requested_harness,
        candidates,
        per_profile_reasons,
        now_ms,
        limit_id,
    ))
}

impl SelectionError {
    pub fn exhausted(
        requested_harness: AccountHarnessKind,
        candidates: &[SelectionCandidate],
        per_profile_reasons: BTreeMap<AccountProfileId, Reason>,
        now_ms: i64,
        limit_id: Option<&str>,
    ) -> Self {
        let earliest_reset_at_ms = candidates
            .iter()
            .filter(|c| c.harness == requested_harness)
            .filter(|c| {
                !matches!(
                    per_profile_reasons.get(&c.profile_id),
                    Some(
                        Reason::HarnessMismatch
                            | Reason::OwnerMismatch
                            | Reason::Disabled
                            | Reason::Retired
                    )
                )
            })
            .filter_map(|c| c.earliest_blocking_reset(limit_id, now_ms))
            .min();
        let per_profile_breakdowns = candidates
            .iter()
            .filter_map(|c| {
                per_profile_reasons
                    .get(&c.profile_id)
                    .map(|reason| c.breakdown(*reason, now_ms))
            })
            .collect();
        Self::NoHealthyProfile {
            per_profile_reasons,
            per_profile_breakdowns,
            earliest_reset_at_ms,
            time_until_earliest_reset_ms: time_left(earliest_reset_at_ms, now_ms),
        }
    }
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod tests;
