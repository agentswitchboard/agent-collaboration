//! Switchboard status reads use the last runtime observation and current stored policy.
use super::{AccountController, ControllerError, quota_refresh::KnownUsage};
use crate::{AccountAdapterRegistry, PoolRequest, RuntimeStatus};
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    AccountHealthStateTag, AccountPoolStatusSnapshot, AccountProfile, AccountProfileStorePort,
    AccountRouterHookPort, AdapterPortError, ExhaustionScope, PersonId, PoolExhaustionSummary,
    ProfileAdminStatus, ProfileIneligibilityReason as Reason, ProfilePoolStatusEntry,
    ProfileQuotaHealth, ProfileRuntimeStateTag, ProfileStatusReason, SessionPinStorePort,
};
use switchboard_account_machines::{
    HealthState, PrincipalHealth, QuotaRunRateEstimate, SelectionCandidate, time_left,
};

/// One atomic view of the account and the usage read behind it.
pub struct LocalProfileStatus {
    pub profile: ProfilePoolStatusEntry,
    pub last_read_at_ms: Option<i64>,
    pub read_failed: bool,
}

pub(super) struct CachedRuntime {
    pub(super) observed_at_ms: i64,
    pub(super) status: RuntimeStatus,
    pub(super) run_rate: BTreeMap<u32, QuotaRunRateEstimate>,
}

impl CachedRuntime {
    pub(super) fn candidate(
        &self,
        profile: AccountProfile,
        usage: KnownUsage,
    ) -> SelectionCandidate {
        SelectionCandidate {
            profile_id: profile.profile_id,
            harness: profile.harness,
            label: profile.label,
            owner_person_id: profile.owner_person_id,
            auth_method: profile.auth_method,
            admin_status: profile.admin_status,
            credit_usage_policy: profile.credit_usage_policy,
            weekly_quota_floor_bps: profile.weekly_quota_floor_bps,
            principal: self.status.principal,
            runtime_alive: self.status.runtime_alive,
            cooldown_until_ms: self.status.cooldown_until_ms,
            quota_unavailable: usage.read_failed,
            quota: usage.quota,
            load_snapshot: Default::default(),
            run_rate: self.run_rate.clone(),
        }
    }
}

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    /// Serialize status reads from profile lookup through revision assignment.
    /// Selection and observation never wait on this asynchronous lock.
    pub async fn pool_status_snapshot(
        &self,
        scope: &ExhaustionScope,
        requester: &PersonId,
        limit_id: Option<&str>,
    ) -> Result<AccountPoolStatusSnapshot, ControllerError> {
        let mut revision = self.snapshot_revision.lock().await;
        let (profiles, pool, observed_at_ms) =
            self.inspect_pool(scope, requester, limit_id).await?;
        *revision = revision
            .checked_add(1)
            .ok_or(AdapterPortError::Unavailable)?;
        Ok(AccountPoolStatusSnapshot {
            snapshot_revision: *revision,
            observed_at_ms,
            scope: scope.clone(),
            profiles: profiles.into_iter().map(|row| row.profile).collect(),
            pool,
        })
    }

    /// Operator reads consume no Central revision and do not start providers.
    pub async fn local_profile_status(
        &self,
        scope: &ExhaustionScope,
        requester: &PersonId,
    ) -> Result<Vec<LocalProfileStatus>, ControllerError> {
        Ok(self.inspect_pool(scope, requester, None).await?.0)
    }

    async fn inspect_pool(
        &self,
        scope: &ExhaustionScope,
        requester: &PersonId,
        limit_id: Option<&str>,
    ) -> Result<(Vec<LocalProfileStatus>, PoolExhaustionSummary, i64), ControllerError> {
        let request = PoolRequest {
            scope,
            requester,
            limit_id,
            active_sessions: &[],
        };
        if !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        let rows = self.store.list_profiles(scope.harness).await?;
        let now = self.now();
        let unchecked = |principal, runtime_alive| CachedRuntime {
            observed_at_ms: now,
            status: RuntimeStatus {
                principal,
                runtime_alive,
                cooldown_until_ms: None,
            },
            run_rate: BTreeMap::new(),
        };
        let cold = unchecked(PrincipalHealth::Unavailable, false);
        // The saved sign-in proves the login. Nothing says that its program is unhealthy, so
        // the reason named for this account is its unknown quota. Selection makes the check.
        let signed_in = unchecked(PrincipalHealth::Authenticated, true);
        let health = self
            .health
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?;
        let runtime = self
            .runtime
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?;
        let balancer = self.lock()?;
        let mut profiles = Vec::new();
        let mut reasons = Vec::new();
        let mut earliest = None;
        for profile in rows.into_iter().filter(|p| request.allows(p)) {
            let id = profile.profile_id;
            let principal_slot_id = profile.principal_slot_id;
            let cached = runtime.get(&id);
            let observed = health.get(&id);
            let known = cached.unwrap_or(if self.sign_in_count(id) > 0 {
                &signed_in
            } else {
                &cold
            });
            let usage = health.known(id);
            let last_read_at_ms = usage.numbers_at_ms;
            let read_failed = usage.read_failed;
            let mut candidate = known.candidate(profile, usage);
            self.apply_login_refusal(&mut candidate)?;
            Self::sample_load(&balancer, std::slice::from_mut(&mut candidate), now);
            // An account without a check is never shown as usable, even with a known quota.
            let ineligibility_reason = request
                .health(&candidate, now)
                .err()
                .or(cached.is_none().then_some(Reason::QuotaUnavailable));
            if let Some(reason) = ineligibility_reason {
                reasons.push(ProfileStatusReason {
                    profile_id: id,
                    reason,
                });
                if !matches!(
                    reason,
                    Reason::Disabled | Reason::Retired | Reason::Draining
                ) && let Some(reset) = candidate.earliest_blocking_reset(limit_id, now)
                {
                    earliest = Some(earliest.map_or(reset, |old: i64| old.min(reset)));
                }
            }
            let health_state_tag = match observed.map(|h| &h.state) {
                None | Some(HealthState::Unknown) => AccountHealthStateTag::Unknown,
                Some(HealthState::Healthy) => AccountHealthStateTag::Healthy,
                Some(HealthState::Degraded) => AccountHealthStateTag::Degraded,
                Some(HealthState::Blocked) => AccountHealthStateTag::Blocked,
            };
            let runtime_state_tag = if cached.is_none()
                || matches!(
                    candidate.admin_status,
                    ProfileAdminStatus::Disabled | ProfileAdminStatus::Retired
                ) {
                ProfileRuntimeStateTag::Stopped
            } else if candidate.runtime_alive {
                ProfileRuntimeStateTag::Ready
            } else {
                ProfileRuntimeStateTag::Unhealthy
            };
            use switchboard_account_contracts::ProfilePrincipalStateTag as Tag;
            let profile = ProfilePoolStatusEntry {
                principal_slot_id,
                principal_state_tag: match candidate.principal {
                    PrincipalHealth::Authenticated => Tag::Authenticated,
                    PrincipalHealth::PrincipalMismatch => Tag::PrincipalMismatch,
                    PrincipalHealth::ReauthRequired => Tag::ReauthRequired,
                    PrincipalHealth::SignedOut => Tag::SignedOut,
                    PrincipalHealth::Unavailable => Tag::Unavailable,
                },
                profile_id: id,
                windows: candidate.window_summaries(now),
                credits_summary: candidate
                    .quota
                    .as_ref()
                    .map(ProfileQuotaHealth::credits_summary)
                    .unwrap_or_default(),
                label: candidate.label,
                harness: candidate.harness,
                owner_person_id: candidate.owner_person_id,
                auth_method: candidate.auth_method,
                admin_status: candidate.admin_status,
                health_state_tag,
                runtime_state_tag,
                credit_policy: candidate.credit_usage_policy,
                credits_blocked_by_policy: ineligibility_reason
                    == Some(Reason::CreditsBlockedByPolicy),
                weekly_quota_floor_bps: candidate.weekly_quota_floor_bps,
                ineligibility_reason,
                load: candidate.load_snapshot,
            };
            profiles.push(LocalProfileStatus {
                profile,
                last_read_at_ms,
                read_failed,
            });
        }
        let count = |n| u32::try_from(n).map_err(|_| AdapterPortError::Unavailable);
        let blocked_count = count(reasons.len())?;
        let pool = PoolExhaustionSummary {
            exhaustion_episode_state_tag: self.episodes.state_tag(scope),
            earliest_reset_at_ms: earliest,
            time_until_earliest_reset_ms: time_left(earliest, now),
            usable_count: count(profiles.len())? - blocked_count,
            blocked_count,
            blocked_with_credits_count: count(
                profiles
                    .iter()
                    .filter(|p| p.profile.credits_blocked_by_policy)
                    .count(),
            )?,
            reasons,
        };
        Ok((profiles, pool, now))
    }
}
