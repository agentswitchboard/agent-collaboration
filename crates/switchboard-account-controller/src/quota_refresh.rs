//! What is known about the usage of each account: reports of its program, and the reads.
use super::{
    AccountAdapterRegistry, AccountController, AccountHealth, AccountHealthAndSelectionMachine,
    AccountProfileId, AccountProfileStorePort, AccountRouterHookPort, AdapterPortError,
    ControllerError, HealthEvent, PoolRequest, ProfileQuotaHealth, QuotaUpdateKind,
    SessionPinStorePort, SessionRef,
};
use crate::usage_reads::{UsageReadReason, UsageReads};
use futures_util::{StreamExt, stream::FuturesUnordered};
use router_clock::RuntimeClock;
use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, ExhaustionScope, ObservationId, ProfileAdminStatus,
    QuotaRunRateObservation,
};
use switchboard_account_machines::{AccountHealthEffect, HealthState, confirms_recovery};

#[derive(Default)]
struct Observation {
    generation: u64,
    health: AccountHealth,
    /// When the windows in `health` were reported. A report can leave them out.
    numbers_at_ms: Option<i64>,
    read_failed: bool,
    limits_not_applicable_at_sign_in: Option<u64>,
}

/// The usage of an account as a choice sees it.
#[derive(Default)]
pub(super) struct KnownUsage {
    pub(super) quota: Option<ProfileQuotaHealth>,
    pub(super) numbers_at_ms: Option<i64>,
    /// The last read gave no answer. What was known before may be over.
    pub(super) read_failed: bool,
    pub(super) generation: u64,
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
        if !quota.windows.is_empty() {
            self.numbers_at_ms = Some(quota.observed_at_ms);
        }
        if kind == QuotaUpdateKind::AuthoritativeFull {
            self.read_failed = false;
        }
        Ok(effects)
    }

    /// What the last reports refuse: the whole account, and models by their limit.
    fn refusals(&self) -> (bool, Vec<String>) {
        let models = self.health.quota.iter().flat_map(|quota| &quota.buckets);
        (
            self.health.state == HealthState::Blocked,
            models
                .filter(|(_, limit)| limit.exhausted())
                .map(|(id, _)| id.clone())
                .collect(),
        )
    }
}

#[derive(Default)]
pub(super) struct QuotaObservations(BTreeMap<AccountProfileId, Observation>);

impl QuotaObservations {
    pub(super) fn get(&self, id: &AccountProfileId) -> Option<&AccountHealth> {
        self.0.get(id).map(|entry| &entry.health)
    }

    pub(super) fn login_changed(&mut self, id: AccountProfileId) {
        if let Some(entry) = self.0.get_mut(&id) {
            entry.read_failed = false;
        }
    }

    pub(super) fn known(&self, id: AccountProfileId) -> KnownUsage {
        self.0
            .get(&id)
            .map_or_else(KnownUsage::default, |entry| KnownUsage {
                quota: entry.health.quota.clone(),
                numbers_at_ms: entry.numbers_at_ms,
                read_failed: entry.read_failed,
                generation: entry.generation,
            })
    }
}

// Keep only the claim across provider I/O. Cancellation releases it too.
pub(super) struct ReadClaim<'a> {
    reads: &'a Mutex<UsageReads>,
    changed: &'a tokio::sync::Notify,
    clock: &'a dyn RuntimeClock,
    id: AccountProfileId,
}

impl Drop for ReadClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut reads) = self.reads.lock() {
            reads.ended(self.id, self.clock.monotonic_now());
        }
        self.changed.notify_one();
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
    pub(super) fn known_usage(&self, id: AccountProfileId) -> Result<KnownUsage, ControllerError> {
        Ok(self
            .health
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .known(id))
    }

    /// Nothing, while another read of the account runs.
    pub(super) fn claim_read(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<ReadClaim<'_>>, ControllerError> {
        let began = self
            .reads
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .begin(id);
        // Built only for a read that began: a claim ends its read when it is dropped.
        Ok(began.then(|| ReadClaim {
            reads: &self.reads,
            changed: &self.reads_changed,
            clock: &*self.clock,
            id,
        }))
    }

    /// Something happened on the account that can have changed its usage. The read comes when
    /// `run_usage_reads` may start it.
    pub fn want_usage_read(
        &self,
        id: AccountProfileId,
        harness: AccountHarnessKind,
        reason: UsageReadReason,
    ) {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .want(id, harness, reason);
        self.reads_changed.notify_one();
    }

    /// Read the wanted usage of every account, for as long as this is polled. One task runs it.
    pub async fn run_usage_reads(
        &self,
        machine: &workspace_ids::MachineId,
        sessions_on: impl Fn(AccountHarnessKind) -> Vec<SessionRef>,
    ) {
        let mut running = FuturesUnordered::new();
        loop {
            let now = self.clock.monotonic_now();
            let due = self
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .due(now);
            let next = match due {
                Ok(due) => {
                    for id in due {
                        if let Ok(Some(claim)) = self.claim_read(id) {
                            running.push(self.read_wanted(machine, &sessions_on, claim));
                        }
                    }
                    None
                }
                Err(next) => Some(next),
            };
            let later = async {
                match next {
                    // The reads just begun are polled below, and the others looked at again.
                    None => {}
                    Some(Some(at)) => self.clock.sleep_until(at).await,
                    Some(None) => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                Some(()) = running.next() => {}
                () = self.reads_changed.notified() => {}
                () = later => {}
            }
        }
    }

    async fn read_wanted(
        &self,
        machine: &workspace_ids::MachineId,
        sessions_on: &impl Fn(AccountHarnessKind) -> Vec<SessionRef>,
        claim: ReadClaim<'_>,
    ) {
        let id = claim.id;
        if let Err(error) = self.read_usage(machine, sessions_on, claim).await {
            tracing::warn!(account = %String::from(id), %error, "an account's usage was not read");
        }
    }

    async fn read_usage(
        &self,
        machine: &workspace_ids::MachineId,
        sessions_on: &impl Fn(AccountHarnessKind) -> Vec<SessionRef>,
        claim: ReadClaim<'_>,
    ) -> Result<(), ControllerError> {
        let Some(profile) = self.store.load_profile(claim.id).await?.filter(|profile| {
            !matches!(
                profile.admin_status,
                ProfileAdminStatus::Disabled | ProfileAdminStatus::Retired
            )
        }) else {
            return Ok(());
        };
        let scope = ExhaustionScope {
            machine_id: machine.clone(),
            harness: profile.harness,
            owner_person_id: profile.owner_person_id.clone(),
        };
        let sessions = sessions_on(profile.harness);
        let request = PoolRequest {
            scope: &scope,
            requester: &profile.owner_person_id,
            limit_id: None,
            active_sessions: &sessions,
        };
        let before = self.known_usage(profile.profile_id)?.read_failed;
        let read = self.refresh_quota(&profile, claim).await?;
        let failed = self.known_usage(profile.profile_id)?.read_failed;
        if (read.is_some() || failed != before)
            && let Some(notify) = self.quota_changed.get()
        {
            notify();
        }
        let Some((fresh, _, at)) = read else {
            return Ok(());
        };
        self.record_run_rate(profile.profile_id, &fresh, at).await?;
        self.report_pool(&request, true).await
    }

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
                    let known = self.known_usage(id)?.generation;
                    let candidate = self.candidate(profile.clone(), self.now()).await?;
                    if candidate.principal
                    != switchboard_account_machines::PrincipalHealth::Authenticated
                    // The first look at an account has just read it.
                    || (known == 0 && self.known_usage(id)?.generation > 0)
                    {
                        return Ok::<_, ControllerError>(());
                    }
                    if let Some(claim) = self.claim_read(id)? {
                        self.refresh_quota(&profile, claim).await?;
                    }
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
        let mut effects = {
            let mut states = self
                .health
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let entry = states.0.entry(id).or_default();
            let (blocked, models) = entry.refusals();
            let effects = entry.apply(&quota, kind)?;
            let (now_blocked, now_models) = entry.refusals();
            if kind == QuotaUpdateKind::SparseIncremental
                && ((now_blocked && !blocked) || now_models.iter().any(|m| !models.contains(m)))
            {
                self.want_usage_read(id, profile.harness, UsageReadReason::Refusal);
            }
            effects
        };
        let claim = if effects.contains(&AccountHealthEffect::RefreshRateLimits) {
            let claim = self.claim_read(id)?;
            if claim.is_none() {
                // The read that runs began before this report.
                self.want_usage_read(id, profile.harness, UsageReadReason::Refusal);
            }
            claim
        } else {
            None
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
        self.report_pool(request, full_read).await?;
        Ok(effects)
    }

    /// Tell the sessions of the pool when its last account was used up, or one came back.
    async fn report_pool(
        &self,
        request: &PoolRequest<'_>,
        full_read: bool,
    ) -> Result<(), ControllerError> {
        let now = self.now();
        // Claude's immediate get_usage sync can hold the same profile lock as the
        // report. Keep the report pending through that sync: the read can fail
        // without producing another observation of the typed refusal.
        let purpose = if request.scope.harness == AccountHarnessKind::Claude {
            super::ProbePurpose::ClaudeUsageReport
        } else {
            super::ProbePurpose::Observation
        };
        let (mut pool, complete) = self.pool(request, purpose).await?;
        if !complete {
            return Ok(());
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
        Ok(())
    }

    pub(super) fn read_account_quota<'a>(
        &'a self,
        profile: &'a AccountProfile,
    ) -> impl Future<Output = Result<ProfileQuotaHealth, AdapterPortError>> + Send + 'a {
        let generation = self.sign_in_count(profile.profile_id);
        let adapters = &self.adapters;
        let health = &self.health;
        async move {
            use switchboard_account_contracts::HarnessAuthMethod;
            if profile.harness != AccountHarnessKind::Claude
                || profile.auth_method == HarnessAuthMethod::OAuth
            {
                return adapters.initial_quota(profile).await;
            }
            let id = profile.profile_id;

            if health
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?
                .0
                .get(&id)
                .is_some_and(|entry| entry.limits_not_applicable_at_sign_in == Some(generation))
            {
                return Err(AdapterPortError::NotSupported);
            }
            let result = adapters.initial_quota(profile).await;
            if matches!(result, Err(AdapterPortError::NotSupported)) {
                health
                    .lock()
                    .map_err(|_| AdapterPortError::Unavailable)?
                    .0
                    .entry(id)
                    .or_default()
                    .limits_not_applicable_at_sign_in = Some(generation);
            }
            result
        }
    }

    async fn refresh_quota(
        &self,
        profile: &AccountProfile,
        claim: ReadClaim<'_>,
    ) -> Result<Option<(ProfileQuotaHealth, bool, i64)>, ControllerError> {
        let id = claim.id;
        let generation = self.known_usage(id)?.generation;
        let read = self.read_account_quota(profile).await;
        if matches!(read, Err(AdapterPortError::Busy(_))) {
            self.want_usage_read(id, profile.harness, UsageReadReason::Work);
        }
        self.keep_read(id, generation, read)
    }

    /// Keep the answer of a full read that began at `generation`, unless a report came in
    /// meanwhile. Answers what was read, whether it confirms a recovery, and the time.
    pub(super) fn keep_read(
        &self,
        id: AccountProfileId,
        generation: u64,
        read: Result<ProfileQuotaHealth, AdapterPortError>,
    ) -> Result<Option<(ProfileQuotaHealth, bool, i64)>, ControllerError> {
        let after_now = self.now();
        let mut states = self
            .health
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?;
        let entry = states.0.entry(id).or_default();
        let fresh = match read {
            Ok(fresh) if fresh.observed_at_ms <= after_now => fresh,
            Ok(_) => return Ok(None),
            Err(AdapterPortError::Unavailable) => {
                entry.read_failed = true;
                return Ok(None);
            }
            Err(AdapterPortError::NotSupported | AdapterPortError::Busy(_)) => return Ok(None),
        };
        // Provider timestamps cannot order a refusal and a probe in the same tick.
        if entry.generation != generation {
            return Ok(None);
        }
        let confirmed = match &entry.health.quota {
            Some(previous) => {
                if !has_telemetry(&fresh) {
                    entry.read_failed = false;
                    return Ok(None);
                }
                if fresh.observed_at_ms < previous.observed_at_ms {
                    return Ok(None);
                }
                confirms_recovery(previous, &fresh)
            }
            None => false,
        };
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
