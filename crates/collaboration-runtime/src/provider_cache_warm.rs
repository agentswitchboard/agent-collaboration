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
    cache_warm_machine::{CacheWarmEffect, CacheWarmEvent, CacheWarmMachine, WarmCadence},
    cache_warm_policy::{
        PolicyWarmCadence, WarmFireDecision, WarmInstant, WarmScheduleDecision, WarmTimerKind,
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

const POLICY_RETRIES: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];

/// The text of every warm prompt.
pub const WARM_PROMPT_TEXT: &str = "Cache warm: reply ok";

/// Caps concurrent Central keep-warm lookups per warm owner so refresh bursts
/// cannot saturate the shared 8-slot machine-link Central call lane.
const MAX_CONCURRENT_POLICY_RESOLVES: usize = 2;

/// Claude fallback until Central first confirms a policy.
pub const CLAUDE_DEFAULT_POLICY_CADENCE: PolicyWarmCadence = PolicyWarmCadence {
    every: Duration::from_secs(55 * 60),
    keep_warm_for: Duration::from_secs(3 * 3600),
};

/// Antigravity fallback until Central first confirms a policy.
pub const ANTIGRAVITY_DEFAULT_POLICY_CADENCE: PolicyWarmCadence = PolicyWarmCadence {
    every: Duration::from_secs(25 * 60),
    keep_warm_for: Duration::from_secs(3 * 3600),
};

mod invalidated_scopes;
mod session_model_ledger;
mod session_warm_cell;
mod terminal_claude_warm;
pub use terminal_claude_warm::{
    TerminalClaudePeerPort, TerminalClaudeWarmCoordinator, TerminalKeepWarmPolicyPort,
    TerminalPeerSnapshot, TerminalPeerStatus, TerminalWarmPolicyLookup, TerminalWarmWriteOutcome,
};
mod warm_history;
mod warm_ports;
pub use warm_ports::WarmHistory;

use invalidated_scopes::InvalidatedScopes;
pub use session_model_ledger::{SessionModelLedger, confirmed_session_model};
use session_warm_cell::SessionWarmCell;
pub use warm_ports::{
    ResolvedSessionWarmPolicy, WarmChangeNotice, WarmChangeScope, WarmHarness, WarmModelFence,
    WarmPolicyLookup, WarmPolicyResolveFuture, WarmPolicyResolver, WarmPromptFuture,
    WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun, WarmSessionScope,
};

/// Runtime owner driving cache-warm timers, bounded Central lookups, and fenced submissions
/// for all sessions on one provider endpoint.
pub struct ProviderCacheWarmRuntime {
    inner: Arc<WarmInner>,
}

#[derive(Default)]
struct WarmSessionsState {
    sessions: HashMap<String, Arc<StdMutex<SessionWarmCell>>>,
    /// The last unloaded run for a session without an active cell. Its observers may still
    /// have queued events, so reopening the cell requires a strictly newer run.
    unloaded_runs: HashMap<String, WarmRun>,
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
    history_tail: StdMutex<Option<tokio::sync::oneshot::Receiver<()>>>,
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
                history_tail: StdMutex::default(),
            }),
        })
    }

    /// Installs the Central policy resolver once the Central message link starts.
    pub fn install_policy_resolver(&self, resolver: Arc<dyn WarmPolicyResolver>) {
        if self.inner.policy_resolver.set(resolver.clone()).is_ok() {
            if let Some(mut changes) = resolver.changes() {
                let weak = Arc::downgrade(&self.inner);
                let stop = self.inner.shutdown.clone();
                self.inner.record_task(tokio::spawn(async move {
                    use futures_util::StreamExt as _;
                    loop {
                        tokio::select! {
                            () = stop.cancelled() => return,
                            change = changes.next() => {
                                let (Some(inner), Some(scope)) = (weak.upgrade(), change) else { return; };
                                Self { inner }.invalidate_scope(scope.as_ref());
                            }
                        }
                    }
                }));
            }
            let pending = lock(&self.inner.sessions)
                .sessions
                .iter()
                .map(|(id, cell)| (id.clone(), lock(cell).run))
                .collect::<Vec<_>>();
            for (id, run) in pending {
                self.inner.restore_history(&id, run);
            }
        }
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
        self.invalidate_scope(Some(&notice.scope));
    }

    fn invalidate_scope(&self, scope: Option<&WarmChangeScope>) {
        let inner = &self.inner;
        // Record the mutated scope under the same mutex as `sessions` so a concurrent first-turn
        // cell creation cannot miss this notice, while preserving scope precision for unrelated
        // future sessions on this endpoint.
        let entries: Vec<(String, Arc<StdMutex<SessionWarmCell>>)> = {
            let mut state = lock(&inner.sessions);
            if let Some(scope) = scope {
                state.invalidated_scopes.record(scope.clone());
            }
            state
                .sessions
                .iter()
                .map(|(id, cell)| (id.clone(), Arc::clone(cell)))
                .collect()
        };
        for (session_id, cell_ref) in entries {
            let mut cell = lock(&cell_ref);
            if scope.is_some_and(|scope| !cell.matches_notice(scope)) {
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
        let inner = &self.inner;
        let refresh = inner.cell_for_run(session_id, run, |cell| {
            let changed = inner.models.record_for_run(
                &inner.endpoint,
                session_id,
                run,
                confirmed_session_model(settings),
            );
            if changed && inner.policy_resolver.get().is_some() {
                return inner.invalidate_cached_policy(cell);
            }
            None
        });
        inner.restore_history(session_id, run);
        if let Some(Some((run, epoch, cancel))) = refresh {
            inner.spawn_policy_resolve(session_id.to_owned(), run, epoch, cancel);
        }
    }

    /// Forgets the model of a session that left its live run.
    pub fn forget_session_model_for_run(&self, session_id: &str, run: WarmRun) {
        let inner = &self.inner;
        let state = lock(&inner.sessions);
        if inner.stopped.load(Ordering::SeqCst) {
            return;
        }
        // Hold the cell across the ledger mutation and policy invalidation, just as for a
        // settings update. An older run may clear its own ledger entry, but not a newer cell.
        let cell_ref = state.sessions.get(session_id).cloned();
        let mut cell = cell_ref.as_ref().map(|cell| lock(cell));
        drop(state);
        if inner
            .models
            .forget_for_run(&inner.endpoint, session_id, run)
            && inner.policy_resolver.get().is_some()
            && let Some(active) = cell.as_deref_mut()
            && active.run == run
            && let Some((run, epoch, cancel)) = inner.invalidate_cached_policy(active)
        {
            drop(cell);
            inner.spawn_policy_resolve(session_id.to_owned(), run, epoch, cancel);
        }
    }

    /// The ledger this runtime writes, for the Host to share with a session's
    /// self-toggle.
    #[must_use]
    pub fn session_models(&self) -> Arc<SessionModelLedger> {
        Arc::clone(&self.inner.models)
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
                inner.cell_for_run(session_id, run, |cell| {
                    cell.managed.input_joined(input_id);
                    if !managed_mode {
                        let _ = inner.apply_standalone(
                            cell,
                            session_id,
                            CacheWarmEvent::InputJoined {
                                input: input_id.clone(),
                            },
                        );
                    }
                });
            }
            SessionEvent::TurnStarted { input_id, .. } => {
                inner.cell_for_run(session_id, run, |cell| {
                    cell.disarm();
                    cell.cancel_resolve();
                    cell.cancel_submit_fence();
                    cell.managed.turn_started(Some(input_id.clone()));
                    if !managed_mode {
                        let _ = inner.apply_standalone(
                            cell,
                            session_id,
                            CacheWarmEvent::TurnStarted {
                                input: Some(input_id.clone()),
                            },
                        );
                    }
                });
            }
            SessionEvent::TurnEnded { .. } => {
                let at = warm_instant(inner.clock.as_ref());
                let lookup = inner.cell_for_run(session_id, run, |cell| {
                    inner.save_real_end(session_id, cell, managed_mode);
                    if managed_mode {
                        cell.disarm();
                        let epoch = cell.managed.turn_ended(at)?;
                        if cell.resolved_model.is_some() {
                            inner.schedule_cached(cell, session_id, epoch, at);
                            return None;
                        }
                        return Some((epoch, inner.replace_resolve_cancel(cell)));
                    }
                    if let Some(cadence) = inner.standalone_cadence {
                        let _ = cell.managed.turn_ended(at);
                        let _ = inner.apply_standalone(
                            cell,
                            session_id,
                            CacheWarmEvent::TurnEnded {
                                at,
                                now: at,
                                cadence,
                            },
                        );
                    }
                    None
                });
                if let Some(Some((epoch, cancel))) = lookup {
                    inner.spawn_policy_resolve(session_id.to_owned(), run, epoch, cancel);
                }
            }
            SessionEvent::StateChanged {
                state: SessionState::Closed | SessionState::Archived | SessionState::Unloaded,
            } => inner.unload_run(session_id, run),
            SessionEvent::ItemStarted { .. }
            | SessionEvent::ItemUpdated { .. }
            | SessionEvent::ItemCompleted { .. }
            | SessionEvent::InteractionRequested { .. }
            | SessionEvent::InteractionResolved { .. }
            | SessionEvent::StateChanged { .. }
            | SessionEvent::CapabilitiesChanged { .. }
            | SessionEvent::SettingsChanged { .. }
            | SessionEvent::AccountStateChanged { .. }
            | SessionEvent::ResyncRequired { .. } => {}
        }
    }

    /// Cancels every timer, lookup, submit fence, and task, so nothing can submit afterwards.
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.inner.stopped.store(true, Ordering::SeqCst);
        let sessions = std::mem::take(&mut *lock(&self.inner.sessions));
        for cell in sessions.sessions.into_values() {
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
    fn unload_run(self: &Arc<Self>, session_id: &str, run: WarmRun) {
        let mut state = lock(&self.sessions);
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let Some(cell_ref) = state.sessions.get(session_id).cloned() else {
            if state
                .unloaded_runs
                .get(session_id)
                .is_none_or(|unloaded| unloaded.is_older_than(&run))
            {
                state.unloaded_runs.insert(session_id.to_owned(), run);
            }
            return;
        };
        let mut cell = lock(&cell_ref);
        if cell.run != run && !cell.run.is_older_than(&run) {
            return;
        }
        state.sessions.remove(session_id);
        state.unloaded_runs.insert(session_id.to_owned(), run);
        cell.disarm();
        cell.cancel_resolve();
        cell.cancel_submit_fence();
        cell.managed.session_gone();
        let _ = self.apply_standalone(&mut cell, session_id, CacheWarmEvent::SessionGone);
    }

    /// Keep run selection and mutation under one cell lock so an unload cannot
    /// detach the cell between selecting it and applying an observation.
    fn cell_for_run<R>(
        &self,
        session_id: &str,
        run: WarmRun,
        apply: impl FnOnce(&mut SessionWarmCell) -> R,
    ) -> Option<R> {
        #[cfg(test)]
        if let Some(hook) = lock(&self.before_cell_map_lock).take() {
            hook();
        }
        let mut state = lock(&self.sessions);
        if self.stopped.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(unloaded) = state.unloaded_runs.get(session_id) {
            if !unloaded.is_older_than(&run) {
                return None;
            }
            state.unloaded_runs.remove(session_id);
        }
        let cell = Arc::clone(
            state
                .sessions
                .entry(session_id.to_owned())
                .or_insert_with(|| {
                    Arc::new(StdMutex::new(SessionWarmCell::new(
                        run,
                        self.managed_fallback,
                    )))
                }),
        );
        let mut current = lock(&cell);
        drop(state);
        if current.run.is_older_than(&run) {
            current.reset(run);
        }
        (current.run == run).then(|| apply(&mut current))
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
        cell.resolved_model = None;
        let outcome = cell.managed.request_policy_refresh();
        if outcome.cancel_submit_fence {
            cell.cancel_submit_fence();
        }
        let epoch = outcome.spawn_resolve_epoch?;
        Some((cell.run, epoch, self.replace_resolve_cancel(cell)))
    }

    /// Whether the session still runs the model a lookup asked about. A reply
    /// for any other model answers nothing about the policy that applies now.
    fn still_runs(
        &self,
        session_id: &str,
        run: WarmRun,
        asked_model: Option<&SettingValueId>,
    ) -> bool {
        self.models
            .model_for_run(&self.endpoint, session_id, run)
            .as_ref()
            == asked_model
    }

    fn record_task(&self, task: JoinHandle<()>) {
        let mut tasks = lock(&self.tasks);
        tasks.retain(|existing| !existing.is_finished());
        tasks.push(task);
    }
}

mod warm_tasks;

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn machine_instant(clock: &dyn RuntimeClock) -> MonotonicInstant {
    MonotonicInstant::from_elapsed(
        clock
            .monotonic_now()
            .saturating_duration_since(ClockInstant::ZERO)
            .saturating_add(warm_history::HISTORY_WINDOW),
    )
}

fn warm_instant(clock: &dyn RuntimeClock) -> WarmInstant {
    WarmInstant::new(machine_instant(clock), clock.utc_now().timestamp_millis())
}

#[cfg(test)]
#[path = "provider_cache_warm_test.rs"]
mod tests;
