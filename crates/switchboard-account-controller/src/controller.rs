#[path = "account_check.rs"]
mod account_check;
#[path = "live_turn_policy.rs"]
mod live_turn_policy;
#[path = "login_state.rs"]
mod login_state;
#[path = "pool_status.rs"]
mod pool_status;
#[path = "profile_wait.rs"]
mod profile_wait;
#[path = "quota_refresh.rs"]
mod quota_refresh;
use crate::{
    exhaustion_episodes::ExhaustionEpisodeTracker,
    pool::{AccountAdapterRegistry, PoolRequest, RuntimeStatus, loads},
    session_reservation::{Balancer, PendingSessionReservation, ReservationGuard, SharedBalancer},
    usage_reads::UsageReads,
};
use pool_status::CachedRuntime;
pub use pool_status::LocalProfileStatus;
use router_clock::RuntimeClock;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};
use switchboard_account_contracts::{
    AccountProfileId, AccountProfileStorePort, AccountRouterHookEvent as Event,
    AccountRouterHookEventId, AccountRouterHookPort, AdapterPortError, ExhaustionEpisodeId,
    InvalidWeeklyQuotaFloor, ProfileAdminStatus, ProfileIneligibilityReason as Reason,
    ProfileQuotaHealth, QuotaUpdateKind, ReservationId, SessionPinStorePort, WaitEnd,
    WeeklyQuotaFloorBps,
};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, HealthEvent, PrincipalHealth,
    QuotaRunRateEstimator, SelectionCandidate, SelectionError, WeightedDeficitSelector,
    acquire_pinned_profile, pinned_credits_blocked_by_policy, quota_capacity,
    select_for_new_session, time_left,
};
use workspace_ids::SessionRef;

#[derive(Debug, thiserror::Error)]
pub enum ControllerError {
    #[error(transparent)]
    Port(#[from] AdapterPortError),
    #[error(transparent)]
    Selection(#[from] SelectionError),
    #[error(transparent)]
    Pinned(#[from] crate::PinnedRefusal),
    #[error(transparent)]
    Floor(#[from] InvalidWeeklyQuotaFloor),
    #[error("no matching profile or session in this pool")]
    OutsideScope,
    #[error("stale quota observation")]
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbePurpose {
    Create,
    Pinned(AccountProfileId),
    ClaudeUsageReport,
    Observation,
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
    health: Mutex<quota_refresh::QuotaObservations>,
    logins: Mutex<BTreeMap<AccountProfileId, login_state::LoginState>>,
    reads: Mutex<UsageReads>,
    reads_changed: tokio::sync::Notify,
    runtime: Mutex<BTreeMap<AccountProfileId, CachedRuntime>>,
    snapshot_revision: tokio::sync::Mutex<u64>,
    quota_changed: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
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
            logins: Mutex::default(),
            reads: Mutex::default(),
            reads_changed: tokio::sync::Notify::new(),
            runtime: Mutex::default(),
            quota_changed: std::sync::OnceLock::new(),
            snapshot_revision: tokio::sync::Mutex::default(),
            episodes: ExhaustionEpisodeTracker::default(),
            estimator: QuotaRunRateEstimator::new(freshness_window_ms),
        }
    }
    pub fn observe_quota_changes(&self, notify: impl Fn() + Send + Sync + 'static) -> bool {
        self.quota_changed.set(Box::new(notify)).is_ok()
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

    async fn candidate(
        &self,
        profile: switchboard_account_contracts::AccountProfile,
        now: i64,
    ) -> Result<SelectionCandidate, ControllerError> {
        self.probe_candidate(
            profile,
            now,
            Arc::new(tokio::sync::Notify::new()),
            ProbePurpose::Observation,
        )
        .await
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
    /// critical section. No I/O holds the lock.
    async fn select_reserved(
        &self,
        request: &PoolRequest<'_>,
        is_load_bearing: bool,
    ) -> Result<Selected, ControllerError> {
        let (mut pool, complete) = self.pool(request, ProbePurpose::Create).await?;
        let now = self.now();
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
            Err(mut error) => {
                if let SelectionError::NoneAvailable(details) = &mut error {
                    for (&id, reason) in &details.per_profile_reasons {
                        if *reason == switchboard_account_contracts::ProfileIneligibilityReason::QuotaUnavailable {
                            use switchboard_account_machines::WeeklyUsageFailure;
                            let failure = match self.known_usage(id) {
                                Ok(known) if known.read_failed => WeeklyUsageFailure::ProbeUnavailable,
                                Ok(known) if known.quota.as_ref().is_some_and(|quota| quota.windows.iter().any(|w|w.kind == switchboard_account_contracts::QuotaWindowKind::Weekly)) => WeeklyUsageFailure::StaleWindow,
                                Ok(_) => WeeklyUsageFailure::MissingWindow,
                                Err(_) => WeeklyUsageFailure::ProbeUnavailable,
                            };
                            details.weekly_usage_failures.insert(id, failure);
                            self.want_usage_read(id, request.scope.harness, crate::usage_reads::UsageReadReason::Refusal);
                        }
                    }
                }
                // A failed notice must preserve the selection refusal and its reset details.
                if complete {
                    let _ = self.exhausted(request, &pool, &error, now).await;
                }
                Err(error.into())
            }
        }
    }

    /// Whether a new session could run under this profile if its worker were running: its
    /// program is the one thing that keeps it out.
    pub async fn is_kept_out_only_by_its_worker(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
    ) -> Result<bool, ControllerError> {
        let Some(profile) = self
            .store
            .load_profile(id)
            .await?
            .filter(|profile| request.allows(profile))
        else {
            return Ok(false);
        };
        let now = self.now();
        let checked = self.candidate(profile, now).await?;
        // Usage that is not known yet is read once the program runs.
        let floor = checked.quota.as_ref().and(checked.weekly_quota_floor_bps);
        let candidate = SelectionCandidate {
            runtime_alive: true,
            cooldown_until_ms: None,
            weekly_quota_floor_bps: floor,
            ..checked
        };
        Ok(request.health(&candidate, now).is_ok())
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
        let auth_method = pool
            .iter()
            .find(|candidate| candidate.profile_id == selected.id)
            .ok_or(ControllerError::OutsideScope)?
            .auth_method;
        let healthy = pool
            .iter()
            .filter(|c| request.health(c, now).is_ok())
            .count();
        let _ = self.emit_recovery_if_exhausted(request, healthy, now).await;
        self.emit_failover(request, pool, selected.previous, selected.id, now)
            .await;
        Ok(PendingSessionReservation {
            scope: request.scope.clone(),
            auth_method,
            profile_id: selected.id,
            guard: selected.guard,
        })
    }

    /// Pin a session just created on the selected profile's worker, spending the
    /// selection. The returned guard is the session's active load: hold it for as
    /// long as the session lives. Refused, with the reserved load released, unless
    /// this controller selected it for the same pool and person, the session runs
    /// the pool's harness, the profile still has the same owner and auth method, and no other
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
        {
            return Err(ControllerError::OutsideScope);
        }
        self.require_session_harness(session, request.scope.harness)
            .await?;
        let id = pending.profile_id;
        self.store
            .load_profile(id)
            .await?
            .filter(|profile| {
                profile.profile_id == id
                    && request.allows(profile)
                    && profile.auth_method == pending.auth_method
            })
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

    /// The load of a session on the account the caller already found for it.
    pub async fn acquire_session_on(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        profile: AccountProfileId,
        is_load_bearing: bool,
    ) -> Result<ReservationGuard, ControllerError> {
        if session.machine_id != request.scope.machine_id || !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        self.require_profile_harness(profile, request.scope.harness)
            .await?;
        let (_, load) = self
            .acquire(request, session, profile, is_load_bearing)
            .await?;
        Ok(load)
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
        let id = profile.profile_id;
        let now = self.now();
        let candidate = self.candidate(profile, now).await?;
        switchboard_account_machines::evaluate_pinned_warm(&candidate, now, limit)
            .map_err(|reason| crate::PinnedRefusal::new(&candidate, reason, limit, now))?;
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
        let (mut pool, complete) = self.pool(request, ProbePurpose::Pinned(id)).await?;
        let now = self.now();
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
        }
        let candidate = pool
            .iter()
            .find(|c| c.profile_id == id)
            .ok_or(ControllerError::OutsideScope)?;
        acquire_pinned_profile(candidate, request.requester.clone()).map_err(|err| {
            crate::PinnedRefusal::new(candidate, err.reason, request.limit_id, now)
        })?;
        if let Err(reason) = quota_capacity(candidate, now, request.limit_id) {
            let credits_blocked = pinned_credits_blocked_by_policy(candidate, now);
            let event_reason = if credits_blocked {
                Reason::CreditsBlockedByPolicy
            } else {
                reason
            };
            self.report_pinned_exhaustion(
                request,
                session,
                candidate,
                (&pool, complete),
                event_reason,
                now,
            )
            .await?;
            if credits_blocked {
                return Err(crate::PinnedRefusal::new(
                    candidate,
                    Reason::CreditsBlockedByPolicy,
                    request.limit_id,
                    now,
                )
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
        let SelectionError::Exhausted(exhaustion) = error else {
            return Ok(());
        };
        let switchboard_account_machines::SelectionDetails {
            per_profile_breakdowns,
            earliest_reset_at_ms,
            time_until_earliest_reset_ms,
            ..
        } = exhaustion.details();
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
            if pin.is_some_and(|pin| exhaustion.blocked_accounts().any(|(id, _)| id == pin)) {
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
            let error = SelectionError::from_candidates(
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
