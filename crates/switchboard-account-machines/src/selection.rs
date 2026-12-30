use crate::{
    BurnDown, CapacityTier, QuotaRunRateEstimate, WeightedDeficitSelector, assess_burn_down,
};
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
    /// The last read failed, so `quota` only counts where it says that nothing is left.
    /// A provider with no telemetry leaves this false.
    pub quota_unavailable: bool,
    pub quota: Option<ProfileQuotaHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SelectionError {
    #[error(transparent)]
    Busy(#[from] switchboard_account_contracts::BusyAccounts),
    #[error("All accounts exhausted")]
    Exhausted(ExhaustedPool),
    #[error("No account can be used now")]
    NoneAvailable(SelectionDetails),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowanceReason {
    OrdinaryUsageDisallowed,
    SpendControlReached,
    RateLimitReached,
    BucketExhausted,
    CooldownActive,
    BelowWeeklyQuotaFloor,
    CreditsBlockedByPolicy,
}

impl TryFrom<Reason> for AllowanceReason {
    type Error = Reason;
    fn try_from(reason: Reason) -> Result<Self, Reason> {
        Ok(match reason {
            Reason::OrdinaryUsageDisallowed => Self::OrdinaryUsageDisallowed,
            Reason::SpendControlReached => Self::SpendControlReached,
            Reason::RateLimitReached => Self::RateLimitReached,
            Reason::BucketExhausted => Self::BucketExhausted,
            Reason::CooldownActive => Self::CooldownActive,
            Reason::BelowWeeklyQuotaFloor => Self::BelowWeeklyQuotaFloor,
            Reason::CreditsBlockedByPolicy => Self::CreditsBlockedByPolicy,
            Reason::Disabled
            | Reason::Draining
            | Reason::Retired
            | Reason::OwnerMismatch
            | Reason::HarnessMismatch
            | Reason::PrincipalMismatch
            | Reason::SignedOut
            | Reason::ReauthRequired
            | Reason::AuthUnavailable
            | Reason::QuotaUnavailable
            | Reason::RuntimeUnhealthy => return Err(reason),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeeklyUsageFailure {
    ProbeUnavailable,
    MissingWindow,
    StaleWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionDetails {
    pub weekly_usage_failures: BTreeMap<AccountProfileId, WeeklyUsageFailure>,
    pub per_profile_reasons: BTreeMap<AccountProfileId, Reason>,
    pub per_profile_breakdowns: Vec<ProfileExhaustionBreakdown>,
    pub earliest_reset_at_ms: Option<i64>,
    pub time_until_earliest_reset_ms: Option<i64>,
}

/// Only the classifier can pair the diagnostic data with a nonempty set
/// of accounts blocked exclusively by allowance limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExhaustedPool {
    first: (AccountProfileId, AllowanceReason),
    remaining: Vec<(AccountProfileId, AllowanceReason)>,
    details: Box<SelectionDetails>,
}

impl ExhaustedPool {
    pub fn details(&self) -> &SelectionDetails {
        &self.details
    }
    pub fn blocked_accounts(
        &self,
    ) -> impl Iterator<Item = (AccountProfileId, AllowanceReason)> + '_ {
        std::iter::once(self.first).chain(self.remaining.iter().copied())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub struct PinnedProfileError {
    pub profile_id: AccountProfileId,
    pub reason: Reason,
}

impl std::fmt::Display for PinnedProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = if AllowanceReason::try_from(self.reason).is_ok() {
            "Pinned account exhausted"
        } else {
            "No account can be used now"
        };
        write!(
            f,
            "{message}. profile_id={} reason={:?}",
            String::from(self.profile_id),
            self.reason
        )
    }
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
    let mut capacity = assess_burn_down(
        candidate.quota.as_ref(),
        candidate.weekly_floor(),
        candidate.credit_usage_policy,
        candidate.load_snapshot,
        &candidate.run_rate,
        limit_id,
        now_ms,
    )?;
    if candidate.quota_unavailable && capacity.tier != CapacityTier::CreditReserve {
        capacity = BurnDown {
            tier: CapacityTier::Unknown,
            weight: 1,
        };
    }
    Ok(capacity)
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
    let capacity = check_runtime_and_capacity(candidate, now_ms, limit_id)?;
    if candidate.floor_cannot_be_kept() {
        return Err(Reason::QuotaUnavailable);
    }
    Ok(capacity)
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
    quota_capacity(candidate, now_ms, limit_id)
}

pub fn time_left(reset: Option<i64>, now_ms: i64) -> Option<i64> {
    reset.map(|at| at.saturating_sub(now_ms).max(0))
}

/// The weekly floor that holds. Only a subscription has a weekly limit.
pub fn weekly_floor_of(
    auth_method: HarnessAuthMethod,
    floor: Option<WeeklyQuotaFloorBps>,
) -> Option<WeeklyQuotaFloorBps> {
    match auth_method {
        HarnessAuthMethod::OAuth => floor.filter(|floor| floor.as_bps() > 0),
        HarnessAuthMethod::SetupToken | HarnessAuthMethod::ApiKey => None,
    }
}

impl SelectionCandidate {
    /// Restrict this selection's view to the requested Antigravity family. The controller
    /// retains the complete observation for later requests on the other family.
    pub fn select_model_family(&mut self, limit: Option<&str>, now: i64) {
        if self.harness != AccountHarnessKind::Antigravity {
            return;
        }
        let Some(quota) = &mut self.quota else {
            return;
        };
        if !quota
            .buckets
            .keys()
            .any(|key| key.starts_with("gemini-") || key.starts_with("3p-"))
        {
            return;
        }
        let family = if limit == Some("third-party") {
            "3p-"
        } else {
            "gemini-"
        };
        quota.buckets.retain(|key, _| key.starts_with(family));
        quota.windows = quota
            .buckets
            .values()
            .filter_map(|bucket| bucket.window())
            .collect();
        if matches!(
            quota.rate_limit_reached_type,
            Some(
                switchboard_account_contracts::RateLimitReachedType::AccountQuota
                    | switchboard_account_contracts::RateLimitReachedType::SpendLimit
                    | switchboard_account_contracts::RateLimitReachedType::UntimedOrdinaryQuota
            )
        ) {
            return;
        }
        let exhausted = quota.buckets.values().any(|bucket| {
            bucket.exhausted() && bucket.resets_at_ms.is_none_or(|reset| reset > now)
        });
        quota.ordinary_usage_allowed = (!quota.buckets.is_empty()).then_some(!exhausted);
        quota.rate_limit_reached_type = quota
            .windows
            .iter()
            .find(|w| w.exhausted() && w.resets_at_ms.is_none_or(|reset| reset > now))
            .map(|window| match window.kind {
                QuotaWindowKind::Weekly => {
                    switchboard_account_contracts::RateLimitReachedType::WeeklyWindow
                }
                QuotaWindowKind::Short => {
                    switchboard_account_contracts::RateLimitReachedType::ShortWindow
                }
                QuotaWindowKind::Rolling => {
                    switchboard_account_contracts::RateLimitReachedType::RollingWindow
                }
            });
        if family == "3p-" {
            self.run_rate.clear();
        }
    }

    /// The weekly floor that holds for this account.
    pub fn weekly_floor(&self) -> Option<WeeklyQuotaFloorBps> {
        weekly_floor_of(self.auth_method, self.weekly_quota_floor_bps)
    }

    /// Whether the account has a floor and its weekly usage is not known.
    fn floor_cannot_be_kept(&self) -> bool {
        self.weekly_floor().is_some()
            && (self.quota_unavailable
                || !self.quota.as_ref().is_some_and(|quota| {
                    quota
                        .windows
                        .iter()
                        .any(|window| window.kind == QuotaWindowKind::Weekly)
                }))
    }

    pub fn earliest_blocking_reset(&self, limit_id: Option<&str>, now_ms: i64) -> Option<i64> {
        use crate::account_block::{AccountBlock, account_block};
        use crate::burn_down::uses_credit_reserve;

        if self.admin_status != ProfileAdminStatus::Enabled
            || self.principal != PrincipalHealth::Authenticated
            || !self.runtime_alive
            // No reset makes the usage known.
            || self.floor_cannot_be_kept()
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
        let floor = self.weekly_floor();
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
    Err(SelectionError::from_candidates(
        requested_harness,
        candidates,
        per_profile_reasons,
        now_ms,
        limit_id,
    ))
}

impl SelectionError {
    pub fn from_candidates(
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
                            | Reason::Draining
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
        Self::from_breakdowns(per_profile_breakdowns, earliest_reset_at_ms, now_ms)
    }

    pub fn from_breakdowns(
        per_profile_breakdowns: Vec<ProfileExhaustionBreakdown>,
        earliest_reset_at_ms: Option<i64>,
        now_ms: i64,
    ) -> Self {
        let details = SelectionDetails {
            weekly_usage_failures: BTreeMap::new(),
            per_profile_reasons: per_profile_breakdowns
                .iter()
                .map(|b| (b.profile_id, b.reason))
                .collect(),
            per_profile_breakdowns,
            earliest_reset_at_ms,
            time_until_earliest_reset_ms: time_left(earliest_reset_at_ms, now_ms),
        };
        let mut blocked = Vec::new();
        for profile in &details.per_profile_breakdowns {
            let id = profile.profile_id;
            let reason = profile.reason;
            if matches!(
                reason,
                Reason::Disabled
                    | Reason::Draining
                    | Reason::Retired
                    | Reason::OwnerMismatch
                    | Reason::HarnessMismatch
            ) {
                continue;
            }
            let Ok(limit) = AllowanceReason::try_from(reason) else {
                return Self::NoneAvailable(details);
            };
            blocked.push((id, limit));
        }
        let mut blocked = blocked.into_iter();
        match blocked.next() {
            Some(first) => Self::Exhausted(ExhaustedPool {
                first,
                remaining: blocked.collect(),
                details: Box::new(details),
            }),
            None => Self::NoneAvailable(details),
        }
    }

    pub fn details(&self) -> Option<&SelectionDetails> {
        match self {
            Self::Busy(_) => None,
            Self::Exhausted(pool) => Some(pool.details()),
            Self::NoneAvailable(details) => Some(details),
        }
    }
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod tests;
