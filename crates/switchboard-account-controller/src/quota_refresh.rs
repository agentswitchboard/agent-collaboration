use super::{
    AccountAdapterRegistry, AccountController, AccountHealth, AccountHealthAndSelectionMachine,
    AccountProfileId, AccountProfileStorePort, AccountRouterHookPort, AdapterPortError,
    ControllerError, HealthEvent, PoolRequest, ProfileQuotaHealth, QuotaUpdateKind,
    SessionPinStorePort,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};
use switchboard_account_contracts::{AccountProfile, ObservationId, QuotaRunRateObservation};
use switchboard_account_machines::{AccountHealthEffect, confirms_recovery};

#[derive(Default)]
struct Observation {
    generation: u64,
    health: AccountHealth,
}

impl Observation {
    fn apply(
        &mut self,
        quota: &ProfileQuotaHealth,
        kind: QuotaUpdateKind,
    ) -> Result<Vec<AccountHealthEffect>, ControllerError> {
        let (next, effects) = AccountHealthAndSelectionMachine::observe(
            &self.health,
            HealthEvent::Observe {
                quota: quota.clone(),
                kind,
            },
        )
        .ok_or(ControllerError::Stale)?;
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(AdapterPortError::Unavailable)?;
        self.health = next;
        Ok(effects)
    }
}

#[derive(Default)]
pub(super) struct QuotaObservations(BTreeMap<AccountProfileId, Observation>);

impl QuotaObservations {
    pub(super) fn get(&self, id: &AccountProfileId) -> Option<&AccountHealth> {
        self.0.get(id).map(|entry| &entry.health)
    }

    pub(super) fn seed(&mut self, id: AccountProfileId, health: AccountHealth) -> &AccountHealth {
        &self
            .0
            .entry(id)
            .or_insert(Observation {
                generation: 1,
                health,
            })
            .health
    }
}

// Keep only the claim across provider I/O. Cancellation releases it too.
struct RefreshClaim<'a> {
    refreshing: &'a Mutex<BTreeSet<AccountProfileId>>,
    id: AccountProfileId,
    generation: u64,
}

impl Drop for RefreshClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.refreshing.lock() {
            active.remove(&self.id);
        }
    }
}

fn has_telemetry(read: &ProfileQuotaHealth) -> bool {
    read.ordinary_usage_allowed.is_some()
        || read.spend_control_reached.is_some()
        || read.rate_limit_reached_type.is_some()
        || !read.windows.is_empty()
        || !read.buckets.is_empty()
        || read.credits_availability.is_some()
        || read.credits_unlimited.is_some()
        || read.credits_in_use.is_some()
}

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    pub async fn refresh_pool(&self, request: &PoolRequest<'_>) -> Result<(), ControllerError> {
        if !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        let profiles = self.store.list_profiles(request.scope.harness).await?;
        let refreshes =
            profiles
                .into_iter()
                .filter(|p| request.allows(p))
                .map(|profile| async move {
                    let id = profile.profile_id;
                    let candidate = self.candidate(profile.clone(), self.now()).await?;
                    if candidate.principal
                        != switchboard_account_machines::PrincipalHealth::Authenticated
                    {
                        return Ok::<_, ControllerError>(());
                    }
                    let claim = {
                        let states = self
                            .health
                            .lock()
                            .map_err(|_| AdapterPortError::Unavailable)?;
                        let Some(entry) = states.0.get(&id) else {
                            return Ok::<_, ControllerError>(());
                        };
                        if !self
                            .refreshing
                            .lock()
                            .map_err(|_| AdapterPortError::Unavailable)?
                            .insert(id)
                        {
                            return Ok::<_, ControllerError>(());
                        }
                        RefreshClaim {
                            refreshing: &self.refreshing,
                            id,
                            generation: entry.generation,
                        }
                    };
                    self.refresh_quota(&profile, claim).await?;
                    Ok(())
                });
        for result in futures_util::future::join_all(refreshes).await {
            result?;
        }
        Ok(())
    }

    pub async fn observe_quota(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
        quota: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
        is_load_bearing: bool,
    ) -> Result<Vec<AccountHealthEffect>, ControllerError> {
        let profile = self
            .store
            .load_profile(id)
            .await?
            .filter(|p| p.profile_id == id && request.allows(p))
            .ok_or(ControllerError::OutsideScope)?;
        let now = self.now();
        if quota.observed_at_ms > now {
            return Err(ControllerError::Stale);
        }
        let (mut effects, claim) = {
            let mut states = self
                .health
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let entry = states.0.entry(id).or_default();
            let effects = entry.apply(&quota, kind)?;
            let claim = if effects.contains(&AccountHealthEffect::RefreshRateLimits)
                && self
                    .refreshing
                    .lock()
                    .map_err(|_| AdapterPortError::Unavailable)?
                    .insert(id)
            {
                Some(RefreshClaim {
                    refreshing: &self.refreshing,
                    id,
                    generation: entry.generation,
                })
            } else {
                None
            };
            (effects, claim)
        };
        if let Some(notify) = self.quota_changed.get() {
            notify();
        }
        if is_load_bearing {
            self.record_run_rate(id, &quota, now).await?;
        }
        let mut full_read = kind == QuotaUpdateKind::AuthoritativeFull;
        if let Some(claim) = claim
            && let Some((fresh, confirmed, after_now)) = self.refresh_quota(&profile, claim).await?
        {
            full_read = true;
            if confirmed {
                effects.retain(|effect| *effect != AccountHealthEffect::RefreshRateLimits);
            }
            if is_load_bearing {
                self.record_run_rate(id, &fresh, after_now).await?;
            }
        }
        let now = self.now();
        let (mut pool, complete) = self.pool(request, super::ProbePurpose::Observation).await?;
        if !complete {
            return Ok(effects);
        }
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
        }
        let healthy = self.report_if_empty(request, &pool, now).await?;
        if full_read {
            self.emit_recovery_if_exhausted(request, healthy, now)
                .await?;
        }
        Ok(effects)
    }

    async fn refresh_quota(
        &self,
        profile: &AccountProfile,
        claim: RefreshClaim<'_>,
    ) -> Result<Option<(ProfileQuotaHealth, bool, i64)>, ControllerError> {
        let Ok(fresh) = self.adapters.initial_quota(profile).await else {
            return Ok(None);
        };
        let after_now = self.now();
        if fresh.observed_at_ms > after_now || !has_telemetry(&fresh) {
            return Ok(None);
        }
        let mut states = self
            .health
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?;
        let Some(entry) = states.0.get_mut(&claim.id) else {
            return Ok(None);
        };
        // Provider timestamps cannot order a refusal and a probe in the same tick.
        if entry.generation != claim.generation {
            return Ok(None);
        }
        let Some(previous) = &entry.health.quota else {
            return Ok(None);
        };
        if fresh.observed_at_ms < previous.observed_at_ms {
            return Ok(None);
        }
        let confirmed = confirms_recovery(previous, &fresh);
        entry.apply(&fresh, QuotaUpdateKind::AuthoritativeFull)?;
        Ok(Some((fresh, confirmed, after_now)))
    }

    async fn record_run_rate(
        &self,
        id: AccountProfileId,
        quota: &ProfileQuotaHealth,
        now: i64,
    ) -> Result<(), ControllerError> {
        for window in &quota.windows {
            if let Some(reset_at_ms) = window.resets_at_ms
                && reset_at_ms > quota.observed_at_ms
            {
                let observation = QuotaRunRateObservation {
                    observed_at_ms: quota.observed_at_ms,
                    window_minutes: window.window_minutes,
                    reset_at_ms,
                    remaining_bps: window.remaining_basis_points(),
                };
                self.store
                    .record_run_rate_observation(
                        ObservationId::new_v7(now.unsigned_abs(), (self.entropy)()?),
                        id,
                        observation,
                        now,
                    )
                    .await?;
            }
        }
        Ok(())
    }
}
