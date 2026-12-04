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
    MonotonicInstant, SessionGeneration,
    cache_warm_machine::{
        CacheWarm, CacheWarmEffect, CacheWarmEvent, CacheWarmMachine, WarmCadence,
    },
    cache_warm_policy::{
        CacheWarmPolicyCell, PolicyWarmCadence, WarmFireDecision, WarmScheduleDecision,
        WarmTimerKind,
    },
    session_owner::OwnerAddress,
};
use router_clock::{ClockInstant, RuntimeClock};
use session_event_model::{InputId, SessionEvent, SessionState};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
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

/// Caps distinct tracked pre-cell invalidation scopes before conservatively widening to all scopes.
const MAX_TRACKED_INVALIDATED_SCOPES: usize = 256;

/// Default Claude keep-warm cadence when Central is unreachable before first confirmation.
pub const CLAUDE_DEFAULT_POLICY_CADENCE: PolicyWarmCadence = PolicyWarmCadence {
    every: Duration::from_secs(55 * 60),
    keep_warm_for: Duration::from_secs(8 * 3600),
};

/// Identifies one live session owner incarnation for warm prompt submission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WarmRun {
    pub owner: OwnerAddress,
    pub generation: SessionGeneration,
}

/// Harness family matched by keep-warm policy overrides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarmHarness {
    Claude,
    Codex,
    Cursor,
}

/// Scope of a committed (or reply-lost) local keep-warm override change.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum WarmChangeScope {
    Org(String),
    Workspace(String),
    Machine(String),
    Session(String),
}

/// Local mutation notice used to invalidate and refresh only matching sessions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WarmChangeNotice {
    pub scope: WarmChangeScope,
    pub harness: WarmHarness,
}

/// Authoritative Central scope identities observed for one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WarmSessionScope {
    pub organization_id: String,
    pub workspace_id: String,
    pub machine_id: String,
    pub central_session_id: String,
}

impl WarmSessionScope {
    #[must_use]
    pub fn matches_scope(&self, scope: &WarmChangeScope) -> bool {
        match scope {
            WarmChangeScope::Org(id) => self.organization_id == *id,
            WarmChangeScope::Workspace(id) => self.workspace_id == *id,
            WarmChangeScope::Machine(id) => self.machine_id == *id,
            WarmChangeScope::Session(id) => self.central_session_id == *id,
        }
    }
}

/// Authoritative policy resolved for one live session, plus its Central scope tuple.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedSessionWarmPolicy {
    /// `None` means explicitly disabled; `Some(cadence)` means enabled with `cadence`.
    pub cadence: Option<PolicyWarmCadence>,
    /// Central scope tuple used to filter subsequent local change notices.
    pub scope: Option<WarmSessionScope>,
}

/// Outcome of one Central policy lookup for a live session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WarmPolicyLookup {
    /// Central answered with the authoritative policy and scope tuple.
    Resolved(ResolvedSessionWarmPolicy),
    /// Central could not be reached or did not confirm policy; carries the locally-registered
    /// scope when available so scope-filtered invalidation stays exact while offline.
    Unavailable { scope: Option<WarmSessionScope> },
}

pub type WarmPolicyResolveFuture<'a> = Pin<Box<dyn Future<Output = WarmPolicyLookup> + Send + 'a>>;

/// Resolves the authoritative Central keep-warm policy for one session on this Mac.
/// Returns `Unavailable` when Central is unavailable or the session has no active registration.
pub trait WarmPolicyResolver: Send + Sync + 'static {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: WarmHarness,
    ) -> WarmPolicyResolveFuture<'a>;
}

/// The warm prompt was not sent: the session is busy, held, uncertain, fenced, or gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WarmPromptRefused;

pub type WarmPromptFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), WarmPromptRefused>> + Send + 'a>>;

/// Sends the warm prompt to an idle session. Must refuse busy sessions and honour `fence`.
pub trait WarmPromptSubmitter: Send + Sync + 'static {
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        input_id: InputId,
        fence: CancellationToken,
    ) -> WarmPromptFuture<'_>;
}

/// Runtime owner driving cache-warm timers, bounded Central lookups, and fenced submissions
/// for all sessions on one provider endpoint.
pub struct ProviderCacheWarmRuntime {
    inner: Arc<WarmInner>,
}

#[derive(Default)]
struct InvalidatedScopes {
    all: bool,
    scopes: HashSet<WarmChangeScope>,
}

impl InvalidatedScopes {
    fn record(&mut self, scope: WarmChangeScope) {
        if self.all {
            return;
        }
        if !self.scopes.contains(&scope) && self.scopes.len() >= MAX_TRACKED_INVALIDATED_SCOPES {
            self.all = true;
            self.scopes.clear();
            return;
        }
        self.scopes.insert(scope);
    }

    fn matches(&self, scope: Option<&WarmSessionScope>) -> bool {
        if self.all {
            return true;
        }
        match scope {
            Some(known) => self.scopes.iter().any(|s| known.matches_scope(s)),
            // Scope is unknown (e.g. unregistered session or scope-less offline resolver):
            // conservatively suppress compiled fallback if any scope for this harness changed.
            None => !self.scopes.is_empty(),
        }
    }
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
    ) -> Arc<Self> {
        Self::construct(
            harness,
            standalone_cadence,
            managed_fallback,
            endpoint,
            clock,
            submitter,
        )
    }

    fn construct(
        harness: WarmHarness,
        standalone_cadence: Option<WarmCadence>,
        managed_fallback: Option<PolicyWarmCadence>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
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
            // Disarm any armed timer immediately so a stale pre-mutation deadline cannot fire.
            cell.disarm();
            let outcome = cell.managed.request_policy_refresh();
            if outcome.cancel_submit_fence {
                cell.cancel_submit_fence();
            }
            if let Some(epoch) = outcome.spawn_resolve_epoch {
                let run = cell.run;
                let cancel = inner.replace_resolve_cancel(&mut cell);
                drop(cell);
                inner.spawn_policy_resolve(session_id, run, epoch, cancel);
            }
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

    async fn fetch_central_policy(
        &self,
        session_id: &str,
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
            resolved = resolver.resolve_policy(target, self.harness) => resolved,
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
            let resolved = self.fetch_central_policy(&session_id, &cancel).await;
            let next_round = {
                let state = lock(&self.sessions);
                let Some(cell_ref) = state.sessions.get(&session_id).map(Arc::clone) else {
                    return;
                };
                let mut cell = lock(&cell_ref);
                if self.stopped.load(Ordering::SeqCst) || cancel.is_cancelled() || cell.run != run {
                    return;
                }
                let cadence =
                    Self::apply_lookup_to_cell(&mut cell, resolved, &state.invalidated_scopes);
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
        let resolved = self.fetch_central_policy(&session_id, &timer).await;
        let submission = {
            let state = lock(&self.sessions);
            let Some(cell_ref) = state.sessions.get(&session_id).map(Arc::clone) else {
                return;
            };
            let mut cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || timer.is_cancelled() || cell.run != run {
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
        self.submit_warm(&session_id, run, attempt_id, input_id, fence, true)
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
        self.submit_warm(&session_id, run, attempt_id, input_id, fence, false)
            .await;
    }

    async fn submit_warm(
        self: &Arc<Self>,
        session_id: &str,
        run: WarmRun,
        attempt_id: u64,
        input_id: InputId,
        fence: CancellationToken,
        managed: bool,
    ) {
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
            submitted = self.submitter.submit_warm_prompt(target, run, input_id.clone(), fence) => submitted,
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
