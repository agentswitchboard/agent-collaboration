#[path = "pool_status.rs"]
mod pool_status;
use crate::{
    exhaustion_episodes::ExhaustionEpisodeTracker,
    pool::{AccountAdapterRegistry, PoolRequest, RuntimeStatus, loads},
    session_reservation::{Balancer, PendingSessionReservation, ReservationGuard, SharedBalancer},
};
use pool_status::CachedRuntime;
use router_clock::RuntimeClock;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};
use switchboard_account_contracts::{
    AccountProfileId, AccountProfileStorePort, AccountRouterHookEvent as Event,
    AccountRouterHookEventId, AccountRouterHookPort, AdapterPortError, ExhaustionEpisodeId,
    InvalidWeeklyQuotaFloor, ObservationId, ProfileAdminStatus,
    ProfileIneligibilityReason as Reason, ProfileQuotaHealth, QuotaRunRateObservation,
    QuotaUpdateKind, ReservationId, SessionPinStorePort, WeeklyQuotaFloorBps,
};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, AccountHealthEffect, HealthEvent,
    PinnedProfileError, PrincipalHealth, QuotaRunRateEstimator, SelectionCandidate, SelectionError,
    WeightedDeficitSelector, acquire_pinned_profile, pinned_credits_blocked_by_policy,
    quota_capacity, select_for_new_session, time_left,
};
use workspace_ids::SessionRef;

#[derive(Debug, thiserror::Error)]
pub enum ControllerError {
    #[error(transparent)]
    Port(#[from] AdapterPortError),
    #[error(transparent)]
    Selection(#[from] SelectionError),
    #[error(transparent)]
    Pinned(#[from] PinnedProfileError),
    #[error(transparent)]
    Floor(#[from] InvalidWeeklyQuotaFloor),
    #[error("no matching profile or session in this pool")]
    OutsideScope,
    #[error("stale quota observation")]
    Stale,
}

/// A reserved choice, the pool it was made from, and the pool's choice before it.
struct Selected {
    id: AccountProfileId,
    guard: ReservationGuard,
    previous: Option<AccountProfileId>,
    pool: Vec<SelectionCandidate>,
    now: i64,
}

pub struct AccountController<Store, Pins, Hooks, Adapters> {
    clock: Arc<dyn RuntimeClock>,
    entropy: Box<dyn Fn() -> Result<[u8; 10], AdapterPortError> + Send + Sync>,
    store: Store,
    pins: Pins,
    hooks: Hooks,
    adapters: Adapters,
    balancer: SharedBalancer,
    health: Mutex<BTreeMap<AccountProfileId, AccountHealth>>,
    runtime: Mutex<BTreeMap<AccountProfileId, CachedRuntime>>,
    snapshot_revision: tokio::sync::Mutex<u64>,
    episodes: ExhaustionEpisodeTracker,
    estimator: QuotaRunRateEstimator,
}

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    pub fn new(
        clock: Arc<dyn RuntimeClock>,
        entropy: impl Fn() -> Result<[u8; 10], AdapterPortError> + Send + Sync + 'static,
        store: Store,
        pins: Pins,
        hooks: Hooks,
        adapters: Adapters,
        freshness_window_ms: i64,
    ) -> Self {
        Self {
            clock,
            entropy: Box::new(entropy),
            store,
            pins,
            hooks,
            adapters,
            balancer: SharedBalancer::default(),
            health: Mutex::default(),
            runtime: Mutex::default(),
            snapshot_revision: tokio::sync::Mutex::default(),
            episodes: ExhaustionEpisodeTracker::default(),
            estimator: QuotaRunRateEstimator::new(freshness_window_ms),
        }
    }
    pub fn store(&self) -> &Store {
        &self.store
    }
    /// The merged quota health last observed for a profile, if any was.
    pub fn quota_health(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<ProfileQuotaHealth>, ControllerError> {
        Ok(self
            .health
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .get(&id)
            .and_then(|health| health.quota.clone()))
    }
    pub fn load_snapshot_for(
        &self,
        id: AccountProfileId,
    ) -> Result<switchboard_account_contracts::ProfileLoadSnapshot, ControllerError> {
        Ok(self.lock()?.book.snapshot(id, self.now()))
    }
    pub async fn prune_run_rate_observations(
        &self,
        retention_ms: i64,
        limit: u32,
    ) -> Result<u64, ControllerError> {
        if retention_ms < 0 || limit == 0 {
            return Err(AdapterPortError::Unavailable.into());
        }
        let cutoff = self.now().saturating_sub(retention_ms).max(0);
        Ok(self
            .store
            .prune_run_rate_observations(cutoff, limit)
            .await?)
    }
    fn now(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
    fn event_id(&self, at: i64) -> Result<AccountRouterHookEventId, AdapterPortError> {
        Ok(AccountRouterHookEventId::new_v7(
            at.unsigned_abs(),
            (self.entropy)()?,
        ))
    }
    fn lock(&self) -> Result<MutexGuard<'_, Balancer>, ControllerError> {
        self.balancer
            .lock()
            .map_err(|_| AdapterPortError::Unavailable.into())
    }

    pub async fn set_weekly_floor(
        &self,
        id: AccountProfileId,
        bps: Option<u16>,
    ) -> Result<(), ControllerError> {
        let floor = bps.map(WeeklyQuotaFloorBps::try_from).transpose()?;
        Ok(self.store.set_weekly_floor(id, floor, self.now()).await?)
    }
    pub async fn set_credit_usage_policy(
        &self,
        id: AccountProfileId,
        policy: switchboard_account_contracts::CreditUsagePolicy,
    ) -> Result<(), ControllerError> {
        Ok(self
            .store
            .set_credit_usage_policy(id, policy, self.now())
            .await?)
    }
    pub async fn set_admin_status(
        &self,
        id: AccountProfileId,
        status: ProfileAdminStatus,
    ) -> Result<(), ControllerError> {
        Ok(self.store.set_admin_status(id, status, self.now()).await?)
    }

    async fn pool(
        &self,
        request: &PoolRequest<'_>,
        now: i64,
    ) -> Result<Vec<SelectionCandidate>, ControllerError> {
        if !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        let profiles = self.store.list_profiles(request.scope.harness).await?;
        let mut candidates = Vec::new();
        for profile in profiles.into_iter().filter(|p| request.allows(p)) {
            candidates.push(self.candidate(profile, now).await?);
        }
        Ok(candidates)
    }

    async fn candidate(
        &self,
        profile: switchboard_account_contracts::AccountProfile,
        now: i64,
    ) -> Result<SelectionCandidate, ControllerError> {
        let id = profile.profile_id;
        // An administratively closed profile may already have no runtime.
        // Its absence must not prevent a healthy sibling from serving.
        let runtime = if matches!(
            profile.admin_status,
            ProfileAdminStatus::Disabled | ProfileAdminStatus::Retired
        ) {
            None
        } else {
            self.adapters.runtime_status(&profile).await.ok()
        };
        let runtime = runtime.unwrap_or(RuntimeStatus {
            principal: PrincipalHealth::Unavailable,
            runtime_alive: false,
            cooldown_until_ms: None,
        });
        let previous = self
            .health
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .get(&id)
            .and_then(|h| h.quota.clone());
        let (quota, quota_unavailable) = match previous {
            Some(health) => (Some(health), false),
            None if runtime.principal != PrincipalHealth::Authenticated
                || !runtime.runtime_alive =>
            {
                (None, false)
            }
            None => match self.adapters.initial_quota(&profile).await {
                Err(AdapterPortError::NotSupported) => (None, false),
                Err(AdapterPortError::Unavailable) => (None, true),
                Ok(quota) => {
                    let (initial, _) = AccountHealthAndSelectionMachine::observe(
                        &AccountHealth::default(),
                        HealthEvent::Observe {
                            quota,
                            kind: QuotaUpdateKind::AuthoritativeFull,
                        },
                    )
                    .ok_or(ControllerError::Stale)?;
                    let cached = self
                        .health
                        .lock()
                        .map_err(|_| AdapterPortError::Unavailable)?
                        .entry(id)
                        .or_insert(initial)
                        .quota
                        .clone();
                    (cached, false)
                }
            },
        };
        let mut run_rate = BTreeMap::new();
        if let Some(quota) = &quota
            && let Some(longest) = quota.windows.iter().map(|w| w.window_minutes).max()
        {
            let observations = self
                .store
                .load_run_rate_observations(id, now.saturating_sub(i64::from(longest) * 60_000))
                .await?;
            for w in &quota.windows {
                if let Some(reset) = w.resets_at_ms {
                    run_rate.insert(
                        w.window_minutes,
                        self.estimator
                            .estimate(now, w.window_minutes, reset, &observations),
                    );
                }
            }
        }
        let cached = CachedRuntime {
            status: runtime,
            quota_unavailable,
            run_rate,
        };
        let candidate = cached.candidate(profile, quota);
        self.runtime
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .insert(id, cached);
        Ok(candidate)
    }
    fn sample_load(balancer: &Balancer, pool: &mut [SelectionCandidate], now: i64) {
        for candidate in pool {
            let mut load = balancer.book.snapshot(candidate.profile_id, now);
            if let Some(rate) = candidate.run_rate.values().max_by_key(|r| r.bps_per_hour) {
                load.confidence = rate.confidence;
                load.run_rate_bps_per_hour = rate.bps_per_hour;
            }
            candidate.load_snapshot = load;
        }
    }

    fn reserve(
        &self,
        balancer: &mut Balancer,
        id: AccountProfileId,
        now: i64,
        bearing: bool,
    ) -> Result<ReservationGuard, ControllerError> {
        let reservation = if bearing {
            Some(ReservationId::new_v7(now.unsigned_abs(), (self.entropy)()?))
        } else {
            None
        };
        if let Some(key) = reservation
            && !balancer.book.reserve(key, id, true)
        {
            return Err(AdapterPortError::Unavailable.into());
        }
        Ok(ReservationGuard {
            balancer: self.balancer.clone(),
            id: reservation,
        })
    }
    fn activate(&self, guard: &ReservationGuard) -> Result<(), ControllerError> {
        if let Some(id) = guard.id {
            self.lock()?.book.activate(id, self.now());
        }
        Ok(())
    }

    /// A session takes profiles only from the harness its own endpoint runs.
    async fn require_session_harness(
        &self,
        session: &SessionRef,
        harness: switchboard_account_contracts::AccountHarnessKind,
    ) -> Result<(), ControllerError> {
        if self.pins.session_harness(session).await? != harness {
            return Err(AdapterPortError::NotSupported.into());
        }
        Ok(())
    }

    async fn require_profile_harness(
        &self,
        id: AccountProfileId,
        harness: switchboard_account_contracts::AccountHarnessKind,
    ) -> Result<(), ControllerError> {
        match self.store.load_profile(id).await? {
            Some(profile) if profile.harness == harness => Ok(()),
            Some(_) => Err(AdapterPortError::NotSupported.into()),
            None => Err(ControllerError::OutsideScope),
        }
    }

    /// The session's durable pin. A stored pin naming another harness's profile is
    /// refused, never honoured.
    async fn harness_pin(
        &self,
        session: &SessionRef,
    ) -> Result<Option<AccountProfileId>, ControllerError> {
        let Some(pin) = self.pins.pinned_profile(session).await? else {
            return Ok(None);
        };
        let harness = self.pins.session_harness(session).await?;
        self.require_profile_harness(pin, harness).await?;
        Ok(Some(pin))
    }

    pub async fn select_and_pin_new_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
        is_load_bearing: bool,
    ) -> Result<(AccountProfileId, ReservationGuard), ControllerError> {
        if session.machine_id != request.scope.machine_id || !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        self.require_session_harness(session, request.scope.harness)
            .await?;
        if let Some(pin) = self.harness_pin(session).await? {
            return self.acquire(request, session, pin, is_load_bearing).await;
        }
        let Selected {
            id,
            guard,
            pool,
            now,
            previous: _,
        } = self.select_reserved(request, is_load_bearing).await?;
        let winner = self.pins.pin_if_absent(session, id).await?;
        if winner != id {
            // A competing writer won: its profile must also run this session's harness.
            self.require_profile_harness(winner, request.scope.harness)
                .await?;
        }
        let result = if winner != id {
            drop(guard);
            self.acquire(request, session, winner, is_load_bearing)
                .await?
        } else {
            self.activate(&guard)?;
            (id, guard)
        };
        let healthy = pool
            .iter()
            .filter(|c| request.health(c, now).is_ok())
            .count();
        let _ = self.emit_recovery_if_exhausted(request, healthy, now).await;
        if winner == id {
            self.emit_failover(request, &pool, previous, id, now).await;
        }
        Ok(result)
    }

    /// New sessions stopped going to `from` because it cannot serve them.
    async fn emit_failover(
        &self,
        request: &PoolRequest<'_>,
        pool: &[SelectionCandidate],
        from: Option<AccountProfileId>,
        to: AccountProfileId,
        now: i64,
    ) {
        if let Some(from) = from
            && let Some(old) = pool.iter().find(|c| c.profile_id == from)
            && let Err(reason) = request.health(old, now)
            && let Ok(event_id) = self.event_id(now)
        {
            // A failed notice never undoes the selection.
            let _ = self
                .hooks
                .emit(Event::AccountFailoverTriggered {
                    event_id,
                    harness: request.scope.harness,
                    from_profile_id: from,
                    to_profile_id: to,
                    reason,
                    load_snapshot: loads(pool),
                    observed_at_ms: now,
                })
                .await;
        }
    }

    /// Choose and reserve a healthy profile. Selection and reservation share one
    /// critical section; no I/O holds the lock. An empty pool reports exhaustion.
    async fn select_reserved(
        &self,
        request: &PoolRequest<'_>,
        is_load_bearing: bool,
    ) -> Result<Selected, ControllerError> {
        let now = self.now();
        let mut pool = self.pool(request, now).await?;
        let selected = {
            let mut balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
            let mut neutral = WeightedDeficitSelector::default();
            let selector = if is_load_bearing {
                balancer.selectors.entry(request.scope.clone()).or_default()
            } else {
                &mut neutral
            };
            match select_for_new_session(
                request.scope.harness,
                &pool,
                request.requester.clone(),
                now,
                request.limit_id,
                selector,
            ) {
                Ok(id) => {
                    let guard = self.reserve(&mut balancer, id, now, is_load_bearing)?;
                    let previous = if is_load_bearing {
                        balancer.last_selected.insert(request.scope.clone(), id)
                    } else {
                        None
                    };
                    Ok((id, guard, previous))
                }
                Err(error) => Err(error),
            }
        };
        match selected {
            Ok((id, guard, previous)) => Ok(Selected {
                id,
                guard,
                previous,
                pool,
                now,
            }),
            Err(error) => {
                // A failed notice must preserve the selection refusal and its reset details.
                let _ = self.exhausted(request, &pool, &error, now).await;
                Err(error.into())
            }
        }
    }

    /// The profile a session the harness has not named yet will be created under.
    /// The returned selection reserves its load until it is settled or dropped.
    pub async fn select_for_new_session(
        &self,
        request: &PoolRequest<'_>,
    ) -> Result<PendingSessionReservation, ControllerError> {
        if !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        let selected = self.select_reserved(request, true).await?;
        let (pool, now) = (&selected.pool, selected.now);
        let healthy = pool
            .iter()
            .filter(|c| request.health(c, now).is_ok())
            .count();
        let _ = self.emit_recovery_if_exhausted(request, healthy, now).await;
        self.emit_failover(request, pool, selected.previous, selected.id, now)
            .await;
        Ok(PendingSessionReservation {
            scope: request.scope.clone(),
            requester: request.requester.clone(),
            profile_id: selected.id,
            guard: selected.guard,
        })
    }

    /// Pin a session just created on the selected profile's worker, spending the
    /// selection. The returned guard is the session's active load: hold it for as
    /// long as the session lives. Refused, with the reserved load released, unless
    /// this controller selected it for the same pool and person, the session runs
    /// the pool's harness, the profile still belongs to the pool, and no other
    /// profile already holds the session: a created session never moves.
    pub async fn pin_created_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        pending: PendingSessionReservation,
    ) -> Result<ReservationGuard, ControllerError> {
        if session.machine_id != request.scope.machine_id
            || !request.authorized()
            || !pending.belongs_to(&self.balancer)
            || pending.scope != *request.scope
            || pending.requester != *request.requester
        {
            return Err(ControllerError::OutsideScope);
        }
        self.require_session_harness(session, request.scope.harness)
            .await?;
        let id = pending.profile_id;
        self.store
            .load_profile(id)
            .await?
            .filter(|profile| request.allows(profile))
            .ok_or(ControllerError::OutsideScope)?;
        if self.pins.pin_if_absent(session, id).await? != id {
            return Err(AdapterPortError::NotSupported.into());
        }
        let guard = pending.guard;
        self.activate(&guard)?;
        Ok(guard)
    }

    pub async fn acquire_pinned_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        is_load_bearing: bool,
    ) -> Result<(AccountProfileId, ReservationGuard), ControllerError> {
        if session.machine_id != request.scope.machine_id || !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        self.require_session_harness(session, request.scope.harness)
            .await?;
        let pin = self
            .harness_pin(session)
            .await?
            .ok_or(ControllerError::OutsideScope)?;
        self.acquire(request, session, pin, is_load_bearing).await
    }

    /// Synthetic warm turns cannot consume a draining or quota-blocked door.
    pub async fn acquire_cache_warm_pin(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<(AccountProfileId, ReservationGuard), ControllerError> {
        if session.machine_id != request.scope.machine_id || !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        self.require_session_harness(session, request.scope.harness)
            .await?;
        let id = self
            .harness_pin(session)
            .await?
            .ok_or(ControllerError::OutsideScope)?;
        let profile = self
            .store
            .load_profile(id)
            .await?
            .filter(|p| p.profile_id == id && request.allows(p))
            .ok_or(ControllerError::OutsideScope)?;
        self.warm_guard(profile, request.limit_id).await
    }

    pub async fn acquire_cache_warm_pin_for_pinned(
        &self,
        machine_id: &workspace_ids::MachineId,
        session: &SessionRef,
    ) -> Result<Option<(AccountProfileId, ReservationGuard)>, ControllerError> {
        if &session.machine_id != machine_id {
            return Err(ControllerError::OutsideScope);
        }
        let Some(pin) = self.harness_pin(session).await? else {
            return Ok(None);
        };
        let profile = self
            .store
            .load_profile(pin)
            .await?
            .filter(|p| p.profile_id == pin)
            .ok_or(ControllerError::OutsideScope)?;
        self.warm_guard(profile, None).await.map(Some)
    }

    async fn warm_guard(
        &self,
        profile: switchboard_account_contracts::AccountProfile,
        limit: Option<&str>,
    ) -> Result<(AccountProfileId, ReservationGuard), ControllerError> {
        use switchboard_account_contracts::CredentialClass;
        let id = profile.profile_id;
        let now = self.now();
        let candidate = self.candidate(profile, now).await?;
        match &candidate.credential {
            CredentialClass::Personal { owner_person_id } => {
                switchboard_account_machines::evaluate_candidate(
                    candidate.harness,
                    &candidate,
                    owner_person_id,
                    now,
                    limit,
                )
            }
            CredentialClass::OrgCommercial { .. } => {
                switchboard_account_machines::evaluate_pinned_warm(&candidate, now, limit)
            }
        }
        .map_err(|reason| PinnedProfileError {
            profile_id: id,
            reason,
        })?;
        Ok((
            id,
            ReservationGuard {
                balancer: self.balancer.clone(),
                id: None,
            },
        ))
    }

    async fn acquire(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        id: AccountProfileId,
        bearing: bool,
    ) -> Result<(AccountProfileId, ReservationGuard), ControllerError> {
        let now = self.now();
        let mut pool = self.pool(request, now).await?;
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
        }
        let candidate = pool
            .iter()
            .find(|c| c.profile_id == id)
            .ok_or(ControllerError::OutsideScope)?;
        acquire_pinned_profile(candidate, request.requester.clone())?;
        if let Err(reason) = quota_capacity(candidate, now, request.limit_id) {
            let credits_blocked = pinned_credits_blocked_by_policy(candidate, now);
            let event_reason = if credits_blocked {
                Reason::CreditsBlockedByPolicy
            } else {
                reason
            };
            let reset = candidate.earliest_blocking_reset(request.limit_id, now);
            let headroom = pool
                .iter()
                .any(|c| c.profile_id != id && request.health(c, now).is_ok());
            if !headroom {
                let _ = self.report_if_empty(request, &pool, now).await;
            }
            let _ = self
                .hooks
                .emit(Event::SessionPinnedAccountExhausted {
                    event_id: self.event_id(now)?,
                    harness: request.scope.harness,
                    session: session.clone(),
                    profile_id: id,
                    reason: event_reason,
                    load_snapshot: candidate.load_snapshot,
                    reset_at_ms: reset,
                    time_until_reset_ms: time_left(reset, now),
                    failover_headroom_available: headroom,
                    observed_at_ms: now,
                })
                .await;
            if credits_blocked {
                return Err(PinnedProfileError {
                    profile_id: id,
                    reason: Reason::CreditsBlockedByPolicy,
                }
                .into());
            }
        }
        let guard = {
            let mut balancer = self.lock()?;
            self.reserve(&mut balancer, id, now, bearing)?
        };
        self.activate(&guard)?;
        Ok((id, guard))
    }

    async fn exhausted(
        &self,
        request: &PoolRequest<'_>,
        pool: &[SelectionCandidate],
        error: &SelectionError,
        now: i64,
    ) -> Result<(), ControllerError> {
        if pool.is_empty() {
            return Ok(());
        }
        let SelectionError::NoHealthyProfile {
            per_profile_breakdowns,
            earliest_reset_at_ms,
            time_until_earliest_reset_ms,
            ..
        } = error;
        let mut affected = BTreeSet::new();
        for session in request.active_sessions {
            if session.machine_id != request.scope.machine_id {
                continue;
            }
            // A stray pin naming another harness's profile is not this pool's session.
            let pin = match self.harness_pin(session).await {
                Ok(pin) => pin,
                Err(ControllerError::Port(AdapterPortError::NotSupported)) => None,
                Err(error) => return Err(error),
            };
            if pin.is_some_and(|pin| pool.iter().any(|c| c.profile_id == pin)) {
                affected.insert(session.clone());
            }
        }
        self.episodes
            .dispatch(request.scope, &self.hooks, |current| {
                if current.is_some() {
                    return Ok(None);
                }
                Ok(Some(Event::AllAccountsExhausted {
                    event_id: self.event_id(now)?,
                    episode_id: ExhaustionEpisodeId::new_v7(now.unsigned_abs(), (self.entropy)()?),
                    scope: request.scope.clone(),
                    per_profile_breakdowns: per_profile_breakdowns.clone(),
                    load_snapshot: loads(pool),
                    earliest_reset_at_ms: *earliest_reset_at_ms,
                    time_until_earliest_reset_ms: *time_until_earliest_reset_ms,
                    affected_sessions: affected.iter().cloned().collect(),
                    observed_at_ms: now,
                }))
            })
            .await?;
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
        let effects = {
            let mut states = self
                .health
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let state = states.entry(profile.profile_id).or_default();
            let (health, effects) = AccountHealthAndSelectionMachine::observe(
                state,
                HealthEvent::Observe {
                    quota: quota.clone(),
                    kind,
                },
            )
            .ok_or(ControllerError::Stale)?;
            *state = health;
            effects
        };
        if is_load_bearing {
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
        }
        let mut pool = self.pool(request, now).await?;
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
        }
        let healthy = self.report_if_empty(request, &pool, now).await?;
        if kind == QuotaUpdateKind::AuthoritativeFull {
            self.emit_recovery_if_exhausted(request, healthy, now)
                .await?;
        }
        Ok(effects)
    }

    async fn emit_recovery_if_exhausted(
        &self,
        request: &PoolRequest<'_>,
        healthy: usize,
        now: i64,
    ) -> Result<(), ControllerError> {
        if healthy > 0 {
            self.episodes
                .dispatch(request.scope, &self.hooks, |current| {
                    let Some(episode_id) = current else {
                        return Ok(None);
                    };
                    Ok(Some(Event::PoolRecovered {
                        event_id: self.event_id(now)?,
                        episode_id,
                        scope: request.scope.clone(),
                        healthy_count: u32::try_from(healthy).unwrap_or(u32::MAX),
                        observed_at_ms: now,
                    }))
                })
                .await?;
        }
        Ok(())
    }

    async fn report_if_empty(
        &self,
        request: &PoolRequest<'_>,
        pool: &[SelectionCandidate],
        now: i64,
    ) -> Result<usize, ControllerError> {
        let mut reasons = BTreeMap::new();
        for candidate in pool {
            if let Err(reason) = request.health(candidate, now) {
                reasons.insert(candidate.profile_id, reason);
            }
        }
        let healthy = pool.len() - reasons.len();
        if healthy == 0 && !pool.is_empty() {
            let error = SelectionError::exhausted(
                request.scope.harness,
                pool,
                reasons,
                now,
                request.limit_id,
            );
            self.exhausted(request, pool, &error, now).await?;
        }
        Ok(healthy)
    }
}
