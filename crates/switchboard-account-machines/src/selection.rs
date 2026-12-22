use crate::quota_merge::exhausted;
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    AccountProfileId, CredentialClass, FailoverPolicyMode, PersonId, ProfileAdminStatus,
    ProfileIneligibilityReason as Reason, ProfileQuotaHealth, ProviderPolicyDescriptor,
    QuotaWindow,
};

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
    pub credential: CredentialClass,
    pub admin_status: ProfileAdminStatus,
    pub principal: PrincipalHealth,
    pub runtime_alive: bool,
    pub cooldown_until_ms: Option<i64>,
    pub quota: Option<ProfileQuotaHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SelectionError {
    #[error("no healthy profile")]
    NoHealthyProfile {
        per_profile_reasons: BTreeMap<AccountProfileId, Reason>,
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
    check_pin(candidate, &requester_person_id)
}

fn check_pin(
    candidate: &SelectionCandidate,
    requester_person_id: &PersonId,
) -> Result<AccountProfileId, PinnedProfileError> {
    let profile_id = candidate.profile_id;
    let refuse = |reason| PinnedProfileError { profile_id, reason };
    if let CredentialClass::Personal { owner_person_id } = &candidate.credential
        && owner_person_id != requester_person_id
    {
        return Err(refuse(Reason::PersonalCrossPersonForbidden));
    }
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
    if quota.ordinary_usage_allowed == Some(false) {
        Some(Reason::OrdinaryUsageDisallowed)
    } else if quota.spend_control_reached == Some(true) {
        Some(Reason::SpendControlReached)
    } else if quota.rate_limit_reached_type.is_some()
        || exhausted(quota.primary)
        || exhausted(quota.secondary)
    {
        Some(Reason::RateLimitReached)
    } else {
        None
    }
}

fn usage_score(
    candidate: &SelectionCandidate,
    requester: &PersonId,
    now_ms: i64,
    limit_id: Option<&str>,
    forbid_rotation: bool,
) -> Result<u8, Reason> {
    check_pin(candidate, requester).map_err(|err| err.reason)?;
    if candidate.admin_status == ProfileAdminStatus::Draining {
        return Err(Reason::Draining);
    }
    if candidate
        .cooldown_until_ms
        .is_some_and(|until| until > now_ms)
    {
        return Err(Reason::CooldownActive);
    }
    let mut usage = None;
    if let Some(quota) = &candidate.quota {
        if let Some(block) = summary_block(quota) {
            return Err(block);
        }
        let bucket = limit_id.and_then(|id| quota.buckets.get(id));
        if bucket.is_some_and(|b| b.exhausted()) {
            return Err(Reason::BucketExhausted);
        }
        let bucket_used = bucket.and_then(|b| {
            b.used_percent()
                .or_else(|| b.remaining_percent().map(|p| 100 - p))
        });
        usage = [
            quota.primary.map(QuotaWindow::used_percent),
            quota.secondary.map(QuotaWindow::used_percent),
            bucket_used,
        ]
        .into_iter()
        .flatten()
        .max();
    }
    if forbid_rotation && matches!(candidate.credential, CredentialClass::Personal { .. }) {
        return Err(Reason::SingleAccountRotationForbidden);
    }
    // Unknown usage sorts behind all known eligible percentages.
    Ok(usage.unwrap_or(100))
}

/// Count draining profiles until retirement or disablement. Filtering by health
/// first would let a temporary outage rotate a single-account personal pool.
pub fn select_for_new_session(
    policy: &ProviderPolicyDescriptor,
    candidates: &[SelectionCandidate],
    requester_person_id: PersonId,
    now_ms: i64,
    limit_id: Option<&str>,
) -> Result<AccountProfileId, SelectionError> {
    let mut personal = candidates.iter().filter(|candidate| {
        matches!(
            candidate.admin_status,
            ProfileAdminStatus::Enabled | ProfileAdminStatus::Draining
        ) && matches!(&candidate.credential, CredentialClass::Personal { owner_person_id }
            if owner_person_id == &requester_person_id)
    });
    let forbid_rotation = match policy.failover_mode {
        FailoverPolicyMode::SingleAccountOnly => personal.nth(1).is_some(),
        FailoverPolicyMode::MultiAccountFailover => false,
    };
    let mut per_profile_reasons = BTreeMap::new();
    let best = candidates
        .iter()
        .filter_map(|candidate| {
            match usage_score(
                candidate,
                &requester_person_id,
                now_ms,
                limit_id,
                forbid_rotation,
            ) {
                Ok(score) => Some((score, candidate.profile_id)),
                Err(reason) => {
                    per_profile_reasons.insert(candidate.profile_id, reason);
                    None
                }
            }
        })
        .min();
    best.map(|(_, id)| id)
        .ok_or(SelectionError::NoHealthyProfile {
            per_profile_reasons,
        })
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod tests;
