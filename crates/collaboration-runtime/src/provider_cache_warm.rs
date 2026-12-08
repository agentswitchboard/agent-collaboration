#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runtime worker keeping managed provider prompt caches warm while sessions sit idle.
//!
//! Pure state machines live in `provider_session_machines` (`cache_warm_machine` and
//! `cache_warm_policy`). This module owns per-session timer execution on the injected
//! `RuntimeClock`, cancel-aware bounded Central policy lookups, scope-filtered local
//! mutation invalidation, and attempt-correlated fenced prompt submission.

use collaboration_protocol::{EndpointRef, SessionId, SessionRef};
use provider_session_machines::{
    MonotonicInstant, ProviderSettingKind,
    cache_warm_machine::{
        CacheWarm, CacheWarmEffect, CacheWarmEvent, CacheWarmMachine, WarmCadence,
    },
    cache_warm_policy::{
        CacheWarmPolicyCell, PolicyWarmCadence, WarmFireDecision, WarmScheduleDecision,
        WarmTimerKind,
    },
    session_owner::SettingEvidence,
    session_setting_machine::SettingValueId,
};
use router_clock::{ClockInstant, RuntimeClock};
use session_event_model::{InputId, SessionEvent, SessionState};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Semaphore, task::JoinHandle};
use tokio_util::sync::CancellationToken;

/// The text of every warm prompt.
pub const WARM_PROMPT_TEXT: &str = "Cache warm: reply ok";

/// Caps concurrent Central keep-warm lookups per warm owner so refresh bursts
/// cannot saturate the shared 8-slot machine-link Central call lane.
const MAX_CONCURRENT_POLICY_RESOLVES: usize = 2;

/// Default Claude keep-warm cadence when Central is unreachable before first
/// confirmation: Central's compiled 55m / 4h.
pub const CLAUDE_DEFAULT_POLICY_CADENCE: PolicyWarmCadence = PolicyWarmCadence {
    every: Duration::from_secs(55 * 60),
    keep_warm_for: Duration::from_secs(4 * 3600),
};

/// Default Antigravity keep-warm cadence when Central is unreachable before
/// first confirmation: Central's compiled 25m / 4h.
pub const ANTIGRAVITY_DEFAULT_POLICY_CADENCE: PolicyWarmCadence = PolicyWarmCadence {
    every: Duration::from_secs(25 * 60),
    keep_warm_for: Duration::from_secs(4 * 3600),
};

mod invalidated_scopes;
mod session_model_ledger;
mod warm_ports;

use invalidated_scopes::InvalidatedScopes;
pub use session_model_ledger::{SessionModelLedger, confirmed_session_model};
pub use warm_ports::{
    ResolvedSessionWarmPolicy, WarmChangeNotice, WarmChangeScope, WarmHarness, WarmModelFence,
    WarmPolicyLookup, WarmPolicyResolveFuture, WarmPolicyResolver, WarmPromptFuture,
    WarmPromptRefused, WarmPromptSubmitter, WarmRun, WarmSessionScope,
};

/// Runtime owner driving cache-warm timers, bounded Central lookups, and fenced submissions
/// for all sessions on one provider endpoint.
pub struct ProviderCacheWarmRuntime {
    inner: Arc<WarmInner>,
}

#[derive(Default)]
struct WarmSessionsState {
    sessions: HashMap<String, Arc<StdMutex<SessionWarmCell>>>,
    /// Scopes invalidated by local mutations for this harness, protected by the same mutex as
    /// `sessions` so a mutation cannot race cell creation or lookup settlement.
    invalidated_scopes: InvalidatedScopes,
}

struct WarmInner {
    endpoint: EndpointRef,
    harness: WarmHarness,
    standalone_cadence: Option<WarmCadence>,
    managed_fallback: Option<PolicyWarmCadence>,
    policy_resolver: OnceLock<Arc<dyn WarmPolicyResolver>>,
    resolve_permits: Arc<Semaphore>,
    #[cfg(test)]
    permit_wait_entered: tokio::sync::Notify,
    #[cfg(test)]
    before_cell_map_lock: StdMutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    clock: Arc<dyn RuntimeClock>,
    submitter: Arc<dyn WarmPromptSubmitter>,
    /// Shared with every endpoint's runtime; this runtime writes its own
    /// sessions' models only while holding that session's cell.
    models: Arc<SessionModelLedger>,
    shutdown: CancellationToken,
    stopped: AtomicBool,
    sessions: StdMutex<WarmSessionsState>,
    tasks: StdMutex<Vec<JoinHandle<()>>>,
}

struct SessionWarmCell {
    run: WarmRun,
    standalone: CacheWarm,
    managed: CacheWarmPolicyCell,
    ever_confirmed: bool,
    scope: Option<WarmSessionScope>,
    timer: Option<CancellationToken>,
    resolve_cancel: Option<CancellationToken>,
    next_attempt_id: u64,
    active_submission: Option<(u64, CancellationToken)>,
}

impl SessionWarmCell {
    fn new(run: WarmRun, fallback: Option<PolicyWarmCadence>) -> Self {
        Self {
            run,
            standalone: CacheWarm::Cold {
                last_real_end: None,
            },
            managed: CacheWarmPolicyCell::new(fallback),
            ever_confirmed: false,
            scope: None,
            timer: None,
            resolve_cancel: None,
            next_attempt_id: 0,
            active_submission: None,
        }
    }

    fn disarm(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.cancel();
        }
    }

    fn cancel_resolve(&mut self) {
        if let Some(cancel) = self.resolve_cancel.take() {
            cancel.cancel();
        }
    }

    fn cancel_submit_fence(&mut self) {
        if let Some((_, fence)) = self.active_submission.take() {
            fence.cancel();
        }
    }

    fn begin_submission(&mut self, shutdown: &CancellationToken) -> (u64, CancellationToken) {
        self.cancel_submit_fence();
        self.next_attempt_id = self.next_attempt_id.wrapping_add(1);
        let attempt_id = self.next_attempt_id;
        let fence = shutdown.child_token();
        self.active_submission = Some((attempt_id, fence.clone()));
        (attempt_id, fence)
    }

    fn matches_notice(&self, scope: &WarmChangeScope) -> bool {
        match &self.scope {
            Some(known) => known.matches_scope(scope),
            // Scope has not yet been confirmed by Central: invalidate conservatively so a
            // session-scoped disable during the first turn cannot be bypassed by compiled fallback.
            None => true,
        }
    }

    fn reset(&mut self, run: WarmRun) {
        self.disarm();
        self.cancel_resolve();
        self.cancel_submit_fence();
        self.run = run;
        self.ever_confirmed = false;
        self.scope = None;
        self.standalone = CacheWarm::Cold {
            last_real_end: None,
        };
        self.managed.reset();
    }
}

impl ProviderCacheWarmRuntime {
    /// Standalone runtime driven solely by a local cadence (no Central policy resolver).
    #[must_use]
    pub fn for_standalone(
        harness: WarmHarness,
        cadence: WarmCadence,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
        models: Arc<SessionModelLedger>,
    ) -> Arc<Self> {
        let managed_fallback = Some(PolicyWarmCadence {
            every: cadence.every,
            keep_warm_for: cadence.keep_warm_for,
        });
        Self::construct(
            harness,
            Some(cadence),
            managed_fallback,
            endpoint,
            clock,
            submitter,
            models,
        )
    }

    /// Central-managed runtime with optional compiled/local fallback cadence.
    #[must_use]
    pub fn for_managed(
        harness: WarmHarness,
        standalone_cadence: Option<WarmCadence>,
        managed_fallback: Option<PolicyWarmCadence>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
        models: Arc<SessionModelLedger>,
    ) -> Arc<Self> {
        Self::construct(
            harness,
            standalone_cadence,
            managed_fallback,
            endpoint,
            clock,
            submitter,
            models,
        )
    }

    fn construct(
        harness: WarmHarness,
        standalone_cadence: Option<WarmCadence>,
        managed_fallback: Option<PolicyWarmCadence>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
        models: Arc<SessionModelLedger>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(WarmInner {
                endpoint,
                harness,
                standalone_cadence,
                managed_fallback,
                policy_resolver: OnceLock::new(),
                resolve_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_POLICY_RESOLVES)),
                #[cfg(test)]
                permit_wait_entered: tokio::sync::Notify::new(),
                #[cfg(test)]
                before_cell_map_lock: StdMutex::new(None),
                clock,
                submitter,
                models,
                shutdown: CancellationToken::new(),
                stopped: AtomicBool::new(false),
                sessions: StdMutex::new(WarmSessionsState::default()),
                tasks: StdMutex::new(Vec::new()),
            }),
        })
    }

    /// Installs the Central policy resolver once the Central message link starts.
    pub fn install_policy_resolver(&self, resolver: Arc<dyn WarmPolicyResolver>) {
        let _ = self.inner.policy_resolver.set(resolver);
    }

    /// Invalidates cached policy to `Stale` and triggers a coalesced refresh only for
    /// sessions whose harness and scope match `notice`.
    pub fn notify_policy_changed(&self, notice: &WarmChangeNotice) {
        let inner = &self.inner;
        if inner.stopped.load(Ordering::SeqCst)
            || inner.policy_resolver.get().is_none()
            || notice.harness != inner.harness
        {
            return;
        }
        // Record the mutated scope under the same mutex as `sessions` so a concurrent first-turn
        // cell creation cannot miss this notice, while preserving scope precision for unrelated
        // future sessions on this endpoint.
        let entries: Vec<(String, Arc<StdMutex<SessionWarmCell>>)> = {
            let mut state = lock(&inner.sessions);
            state.invalidated_scopes.record(notice.scope.clone());
            state
                .sessions
                .iter()
                .map(|(id, cell)| (id.clone(), Arc::clone(cell)))
                .collect()
        };
        for (session_id, cell_ref) in entries {
            let mut cell = lock(&cell_ref);
            if !cell.matches_notice(&notice.scope) {
                continue;
            }
            if let Some((run, epoch, cancel)) = inner.invalidate_cached_policy(&mut cell) {
                drop(cell);
                inner.spawn_policy_resolve(session_id, run, epoch, cancel);
            }
        }
    }

    /// Records the model the session's owner confirms in `settings`. When it
    /// changes, whatever the session's cached policy, armed timer, in-flight
    /// lookup or pending submission assumed about the previous model is
    /// dropped and the policy is resolved again for the new one.
    pub fn observe_session_settings(
        &self,
        session_id: &str,
        run: WarmRun,
        settings: &BTreeMap<ProviderSettingKind, SettingEvidence>,
    ) {
        self.record_session_model(session_id, Some(run), confirmed_session_model(settings));
    }

    /// Forgets the model of a session that left its live run.
    pub fn forget_session_model(&self, session_id: &str) {
        self.record_session_model(session_id, None, None);
    }

    /// The ledger this runtime writes, for the Host to share with a session's
    /// self-toggle.
    #[must_use]
    pub fn session_models(&self) -> Arc<SessionModelLedger> {
        Arc::clone(&self.inner.models)
    }

    /// Writes the ledger while holding the session's cell, so a lookup or
    /// timer settling under that cell sees the new model only together with
    /// the invalidation it causes. `run` limits the invalidation to that run;
    /// `None` invalidates whichever run the cell holds.
    fn record_session_model(
        &self,
        session_id: &str,
        run: Option<WarmRun>,
        model: Option<SettingValueId>,
    ) {
        let inner = &self.inner;
        if inner.stopped.load(Ordering::SeqCst) {
            return;
        }
        let state = lock(&inner.sessions);
        let Some(cell_ref) = state.sessions.get(session_id).map(Arc::clone) else {
            inner.models.record(&inner.endpoint, session_id, model);
            return;
        };
        let mut cell = lock(&cell_ref);
        drop(state);
        let changed = inner.models.record(&inner.endpoint, session_id, model);
        if !changed
            || inner.policy_resolver.get().is_none()
            || run.is_some_and(|run| cell.run != run)
        {
            return;
        }
        if let Some((run, epoch, cancel)) = inner.invalidate_cached_policy(&mut cell) {
            drop(cell);
            inner.spawn_policy_resolve(session_id.to_owned(), run, epoch, cancel);
        }
    }

    /// Feeds one live provider session event into the runtime state machine.
    pub fn observe_live_event(&self, session_id: &str, run: WarmRun, event: &SessionEvent) {
        let inner = &self.inner;
        if inner.stopped.load(Ordering::SeqCst) {
            return;
        }
        let managed_mode = inner.policy_resolver.get().is_some();
        match event {
            SessionEvent::InputAccepted { input_id, .. } => {
                let cell = inner.cell(session_id, run);
                let mut cell = lock(&cell);
                if cell.run == run {
                    cell.managed.input_joined(input_id);
                    if !managed_mode {
                        let _ = inner.apply_standalone(
                            &mut cell,
                            session_id,
                            CacheWarmEvent::InputJoined {
                                input: input_id.clone(),
                            },
                        );
                    }
                }
            }
            SessionEvent::TurnStarted { input_id, .. } => {
                let cell = inner.cell(session_id, run);
                let mut cell = lock(&cell);
                if cell.run == run {
                    cell.disarm();
                    cell.cancel_resolve();
                    cell.cancel_submit_fence();
                    cell.managed.turn_started(Some(input_id.clone()));
                    if !managed_mode {
                        let _ = inner.apply_standalone(
                            &mut cell,
                            session_id,
                            CacheWarmEvent::TurnStarted {
                                input: Some(input_id.clone()),
                            },
                        );
                    }
                }
            }
            SessionEvent::TurnEnded { .. } => {
                let at = machine_instant(inner.clock.as_ref());
                let cell = inner.cell(session_id, run);
                let mut cell = lock(&cell);
                if cell.run != run {
                    return;
                }
                if managed_mode {
                    cell.disarm();
                    if let Some(epoch) = cell.managed.turn_ended(at) {
                        let cancel = inner.replace_resolve_cancel(&mut cell);
                        drop(cell);
                        inner.spawn_policy_resolve(session_id.to_owned(), run, epoch, cancel);
                    }
                } else if let Some(cadence) = inner.standalone_cadence {
                    let _ = cell.managed.turn_ended(at);
                    let _ = inner.apply_standalone(
                        &mut cell,
                        session_id,
                        CacheWarmEvent::TurnEnded { at, cadence },
                    );
                }
            }
            SessionEvent::StateChanged {
                state: SessionState::Closed | SessionState::Unloaded,
            } => {
                let mut state = lock(&inner.sessions);
                if state
                    .sessions
                    .get(session_id)
                    .is_some_and(|cell| lock(cell).run == run)
                    && let Some(cell) = state.sessions.remove(session_id)
                {
                    let mut cell = lock(&cell);
                    cell.disarm();
                    cell.cancel_resolve();
                    cell.cancel_submit_fence();
                    cell.managed.session_gone();
                    let _ =
                        inner.apply_standalone(&mut cell, session_id, CacheWarmEvent::SessionGone);
                }
            }
            SessionEvent::ItemStarted { .. }
            | SessionEvent::ItemUpdated { .. }
            | SessionEvent::ItemCompleted { .. }
            | SessionEvent::InteractionRequested { .. }
            | SessionEvent::InteractionResolved { .. }
            | SessionEvent::StateChanged { .. }
            | SessionEvent::CapabilitiesChanged { .. }
            | SessionEvent::SettingsChanged { .. }
            | SessionEvent::ResyncRequired { .. } => {}
        }
    }

    /// Cancels every timer, lookup, submit fence, and task, so nothing can submit afterwards.
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.inner.stopped.store(true, Ordering::SeqCst);
        for cell in std::mem::take(&mut lock(&self.inner.sessions).sessions).into_values() {
            let mut cell = lock(&cell);
            cell.disarm();
            cell.cancel_resolve();
            cell.cancel_submit_fence();
        }
        let tasks = std::mem::take(&mut *lock(&self.inner.tasks));
        for task in tasks {
            let _ = task.await;
        }
    }
}

impl WarmInner {
    fn cell(&self, session_id: &str, run: WarmRun) -> Arc<StdMutex<SessionWarmCell>> {
        #[cfg(test)]
        if let Some(hook) = lock(&self.before_cell_map_lock).take() {
            hook();
        }
        let mut state = lock(&self.sessions);
        let cell = state
            .sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| {
                Arc::new(StdMutex::new(SessionWarmCell::new(
                    run,
                    self.managed_fallback,
                )))
            });
        let mut current = lock(cell);
        if current.run != run {
            current.reset(run);
        }
        Arc::clone(cell)
    }

    fn replace_resolve_cancel(&self, cell: &mut SessionWarmCell) -> CancellationToken {
        cell.cancel_resolve();
        let cancel = self.shutdown.child_token();
        cell.resolve_cancel = Some(cancel.clone());
        cancel
    }

    /// Drops what the session's cached policy assumed: disarms its timer at
    /// once (so a stale deadline cannot fire), marks the policy stale, fences
    /// a pending submission, and returns the refresh to spawn once the cell is
    /// released (none when it coalesces behind an in-flight lookup).
    fn invalidate_cached_policy(
        &self,
        cell: &mut SessionWarmCell,
    ) -> Option<(WarmRun, u64, CancellationToken)> {
        cell.disarm();
        let outcome = cell.managed.request_policy_refresh();
        if outcome.cancel_submit_fence {
            cell.cancel_submit_fence();
        }
        let epoch = outcome.spawn_resolve_epoch?;
        Some((cell.run, epoch, self.replace_resolve_cancel(cell)))
    }

    /// Whether the session still runs the model a lookup asked about. A reply
    /// for any other model answers nothing about the policy that applies now.
    fn still_runs(&self, session_id: &str, asked_model: Option<&SettingValueId>) -> bool {
        self.models.model_for(&self.endpoint, session_id).as_ref() == asked_model
    }

    fn record_task(&self, task: JoinHandle<()>) {
        let mut tasks = lock(&self.tasks);
        tasks.retain(|existing| !existing.is_finished());
        tasks.push(task);
    }

    fn spawn_policy_resolve(
        self: &Arc<Self>,
        session_id: String,
        run: WarmRun,
        epoch: u64,
        cancel: CancellationToken,
    ) {
        let task =
            tokio::spawn(Arc::clone(self).run_policy_resolve(session_id, run, epoch, cancel));
        self.record_task(task);
    }

    fn apply_lookup_to_cell(
        cell: &mut SessionWarmCell,
        lookup: WarmPolicyLookup,
        invalidated: &InvalidatedScopes,
    ) -> Option<Option<PolicyWarmCadence>> {
        match lookup {
            WarmPolicyLookup::Resolved(policy) => {
                cell.ever_confirmed = true;
                if policy.scope.is_some() {
                    cell.scope = policy.scope;
                }
                Some(policy.cadence)
            }
            WarmPolicyLookup::Unavailable { scope } => {
                if cell.scope.is_none() && scope.is_some() {
                    cell.scope = scope;
                }
                if !cell.ever_confirmed {
                    if invalidated.matches(cell.scope.as_ref()) {
                        cell.managed.mark_stale();
                    } else {
                        cell.managed.restore_unresolved();
                    }
                }
                None
            }
        }
    }

    /// Asks Central for the session's policy under the model it runs now, and
    /// returns that model with the answer so the caller can fence a reply that
    /// outlived a model change.
    async fn fetch_central_policy(
        &self,
        session_id: &str,
        cancel: &CancellationToken,
    ) -> (WarmPolicyLookup, Option<SettingValueId>) {
        let asked_model = self.models.model_for(&self.endpoint, session_id);
        let lookup = self
            .lookup_central_policy(session_id, asked_model.clone(), cancel)
            .await;
        (lookup, asked_model)
    }

    async fn lookup_central_policy(
        &self,
        session_id: &str,
        asked_model: Option<SettingValueId>,
        cancel: &CancellationToken,
    ) -> WarmPolicyLookup {
        if self.shutdown.is_cancelled() || cancel.is_cancelled() {
            return WarmPolicyLookup::Unavailable { scope: None };
        }
        let Some(resolver) = self.policy_resolver.get() else {
            return WarmPolicyLookup::Unavailable { scope: None };
        };
        let Ok(session_id_value) = SessionId::try_from(session_id.to_owned()) else {
            return WarmPolicyLookup::Unavailable { scope: None };
        };
        #[cfg(test)]
        self.permit_wait_entered.notify_waiters();
        let _permit = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return WarmPolicyLookup::Unavailable { scope: None },
            () = cancel.cancelled() => return WarmPolicyLookup::Unavailable { scope: None },
            acquired = self.resolve_permits.acquire() => {
                let Ok(permit) = acquired else {
                    return WarmPolicyLookup::Unavailable { scope: None };
                };
                permit
            }
        };
        if self.shutdown.is_cancelled() || cancel.is_cancelled() {
            return WarmPolicyLookup::Unavailable { scope: None };
        }
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id_value,
        };
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => WarmPolicyLookup::Unavailable { scope: None },
            () = cancel.cancelled() => WarmPolicyLookup::Unavailable { scope: None },
            resolved = resolver.resolve_policy(target, self.harness, asked_model) => resolved,
        }
    }

    async fn run_policy_resolve(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        mut epoch: u64,
        mut cancel: CancellationToken,
    ) {
        loop {
            let (resolved, asked_model) = self.fetch_central_policy(&session_id, &cancel).await;
            let next_round = {
                let state = lock(&self.sessions);
                let Some(cell_ref) = state.sessions.get(&session_id).map(Arc::clone) else {
                    return;
                };
                let mut cell = lock(&cell_ref);
                if self.stopped.load(Ordering::SeqCst) || cancel.is_cancelled() || cell.run != run {
                    return;
                }
                // A reply for a model the session no longer runs answers nothing; the model
                // change already marked the policy stale and queued a refresh for the new one.
                let cadence = if self.still_runs(&session_id, asked_model.as_ref()) {
                    Self::apply_lookup_to_cell(&mut cell, resolved, &state.invalidated_scopes)
                } else {
                    None
                };
                drop(state);
                let now = machine_instant(self.clock.as_ref());
                let (decision, follow_up) = cell
                    .managed
                    .apply_resolved_policy(epoch, now, cadence, true);
                match decision {
                    WarmScheduleDecision::IgnoreStale => {}
                    WarmScheduleDecision::Disarm => cell.disarm(),
                    WarmScheduleDecision::Arm { at, kind, epoch } => {
                        self.arm_managed_timer(
                            &mut cell,
                            &session_id,
                            epoch,
                            kind,
                            ClockInstant::ZERO.after(at.elapsed()),
                        );
                    }
                }
                follow_up.map(|next_epoch| {
                    let next_cancel = self.replace_resolve_cancel(&mut cell);
                    (next_epoch, next_cancel)
                })
            };
            match next_round {
                Some((next_epoch, next_cancel)) => {
                    epoch = next_epoch;
                    cancel = next_cancel;
                }
                None => return,
            }
        }
    }

    fn arm_managed_timer(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        epoch: u64,
        kind: WarmTimerKind,
        deadline: ClockInstant,
    ) {
        cell.disarm();
        let timer = self.shutdown.child_token();
        cell.timer = Some(timer.clone());
        let task = tokio::spawn(Arc::clone(self).run_managed_timer(
            session_id.to_owned(),
            cell.run,
            epoch,
            kind,
            timer,
            deadline,
        ));
        self.record_task(task);
    }

    async fn run_managed_timer(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        epoch: u64,
        kind: WarmTimerKind,
        timer: CancellationToken,
        deadline: ClockInstant,
    ) {
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            () = timer.cancelled() => return,
            () = self.clock.sleep_until(deadline) => {}
        }
        let (resolved, asked_model) = self.fetch_central_policy(&session_id, &timer).await;
        let submission = {
            let state = lock(&self.sessions);
            let Some(cell_ref) = state.sessions.get(&session_id).map(Arc::clone) else {
                return;
            };
            let mut cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || timer.is_cancelled() || cell.run != run {
                return;
            }
            if !self.still_runs(&session_id, asked_model.as_ref()) {
                // The model changed while this timer's lookup was out; the change disarms
                // this timer under the cell, so this only holds if that ordering broke.
                // Never warm on the old model's answer: re-resolve for the current one.
                drop(state);
                if let Some((run, epoch, cancel)) = self.invalidate_cached_policy(&mut cell) {
                    drop(cell);
                    self.spawn_policy_resolve(session_id, run, epoch, cancel);
                }
                return;
            }
            cell.timer = None;
            let cadence =
                Self::apply_lookup_to_cell(&mut cell, resolved, &state.invalidated_scopes);
            drop(state);
            let now = machine_instant(self.clock.as_ref());
            match kind {
                WarmTimerKind::PollPolicy => {
                    match cell.managed.evaluate_poll_timer(epoch, now, cadence, true) {
                        WarmScheduleDecision::IgnoreStale => {}
                        WarmScheduleDecision::Disarm => cell.disarm(),
                        WarmScheduleDecision::Arm { at, kind, epoch } => {
                            self.arm_managed_timer(
                                &mut cell,
                                &session_id,
                                epoch,
                                kind,
                                ClockInstant::ZERO.after(at.elapsed()),
                            );
                        }
                    }
                    None
                }
                WarmTimerKind::FireWarm => match cell.managed.evaluate_fire_timer(
                    epoch,
                    now,
                    cadence,
                    InputId::generate(),
                    true,
                ) {
                    WarmFireDecision::IgnoreStale => None,
                    WarmFireDecision::Suppressed { next_poll } => {
                        if let Some((poll_at, poll_epoch)) = next_poll {
                            self.arm_managed_timer(
                                &mut cell,
                                &session_id,
                                poll_epoch,
                                WarmTimerKind::PollPolicy,
                                ClockInstant::ZERO.after(poll_at.elapsed()),
                            );
                        }
                        None
                    }
                    WarmFireDecision::Rearm { at, kind, epoch } => {
                        self.arm_managed_timer(
                            &mut cell,
                            &session_id,
                            epoch,
                            kind,
                            ClockInstant::ZERO.after(at.elapsed()),
                        );
                        None
                    }
                    WarmFireDecision::SubmitWarm { input } => {
                        let (attempt_id, fence) = cell.begin_submission(&self.shutdown);
                        Some((input, attempt_id, fence))
                    }
                },
            }
        };
        let Some((input_id, attempt_id, fence)) = submission else {
            return;
        };
        // Central authorized this prompt for the model the lookup asked about; the owner
        // admits it only while it still confirms that model.
        let model = WarmModelFence::Authorized(asked_model);
        self.submit_warm(&session_id, run, attempt_id, input_id, fence, model)
            .await;
    }

    fn apply_standalone(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        event: CacheWarmEvent,
    ) -> Option<InputId> {
        let (next, effects) = CacheWarmMachine::apply(&cell.standalone, event)?;
        cell.standalone = next;
        let mut submit = None;
        for effect in effects {
            match effect {
                CacheWarmEffect::ArmTimer { at } => {
                    cell.disarm();
                    let timer = self.shutdown.child_token();
                    cell.timer = Some(timer.clone());
                    let task = tokio::spawn(Arc::clone(self).run_standalone_timer(
                        session_id.to_owned(),
                        cell.run,
                        timer,
                        ClockInstant::ZERO.after(at.elapsed()),
                    ));
                    self.record_task(task);
                }
                CacheWarmEffect::Disarm => cell.disarm(),
                CacheWarmEffect::SubmitWarm { input } => submit = Some(input),
            }
        }
        submit
    }

    async fn run_standalone_timer(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        timer: CancellationToken,
        deadline: ClockInstant,
    ) {
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            () = timer.cancelled() => return,
            () = self.clock.sleep_until(deadline) => {}
        }
        let Some(cadence) = self.standalone_cadence else {
            return;
        };
        let submission = {
            let Some(cell_ref) = lock(&self.sessions)
                .sessions
                .get(&session_id)
                .map(Arc::clone)
            else {
                return;
            };
            let mut cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || timer.is_cancelled() || cell.run != run {
                return;
            }
            cell.timer = None;
            let event = CacheWarmEvent::TimerFired {
                input: InputId::generate(),
                at: machine_instant(self.clock.as_ref()),
                cadence,
            };
            self.apply_standalone(&mut cell, &session_id, event)
                .map(|input| {
                    let (attempt_id, fence) = cell.begin_submission(&self.shutdown);
                    (input, attempt_id, fence)
                })
        };
        let Some((input_id, attempt_id, fence)) = submission else {
            return;
        };
        self.submit_warm(
            &session_id,
            run,
            attempt_id,
            input_id,
            fence,
            WarmModelFence::AnyModel,
        )
        .await;
    }

    /// `model` is the Central-authorized model for a managed prompt, or any model
    /// for a standalone one.
    async fn submit_warm(
        self: &Arc<Self>,
        session_id: &str,
        run: WarmRun,
        attempt_id: u64,
        input_id: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) {
        let managed = matches!(model, WarmModelFence::Authorized(_));
        let Ok(session_id_value) = SessionId::try_from(session_id.to_owned()) else {
            return;
        };
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id_value,
        };
        let submitted = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            submitted = self.submitter.submit_warm_prompt(target, run, input_id.clone(), fence, model) => submitted,
        };
        if let Some(cell_ref) = lock(&self.sessions)
            .sessions
            .get(session_id)
            .map(Arc::clone)
        {
            let mut cell = lock(&cell_ref);
            if cell.run == run {
                if submitted.is_err() && managed {
                    cell.managed.forget_pending_warm_input(&input_id);
                }
                if cell
                    .active_submission
                    .as_ref()
                    .is_some_and(|(active_id, _)| *active_id == attempt_id)
                {
                    cell.active_submission = None;
                    if submitted.is_err() {
                        if managed {
                            cell.managed.warm_refused(&input_id);
                        } else {
                            let _ = self.apply_standalone(
                                &mut cell,
                                session_id,
                                CacheWarmEvent::WarmRefused,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn machine_instant(clock: &dyn RuntimeClock) -> MonotonicInstant {
    MonotonicInstant::from_elapsed(
        clock
            .monotonic_now()
            .saturating_duration_since(ClockInstant::ZERO),
    )
}

#[cfg(test)]
#[path = "provider_cache_warm_test.rs"]
mod tests;
