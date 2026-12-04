//! Keeps provider prompt caches warm while a session sits idle (D1 R16, initiative/D99).
//!
//! One owner per managed ACP endpoint (`ClaudeCode` or `Cursor`), fed every live event
//! the ordered Host publication owner publishes. Each session has its own warm cell on the
//! cache-warm machine (D1 state machines, design note §3.7, §11.7): cold, busy with a real
//! or a warm turn, armed, or warming.
//!
//! When Central is wired (`install_policy_resolver`), effective D99 policy
//! (`session -> machine -> workspace -> org -> compiled default`) is resolved from Central
//! asynchronously on turn end and re-verified right before submitting a warm prompt, so
//! overrides at any scope take effect without blocking synchronous snapshot publication.

mod cache_warm_machine;
mod central_policy_resolver;
mod supervisor_submitter;

pub(crate) use central_policy_resolver::{CentralKeepWarmPolicyResolver, KeepWarmPolicyResolver};
pub(crate) use supervisor_submitter::SupervisorWarmPromptSubmitter;

use crate::{external_provider_supervisor::WarmRun, provider_settings_section::CacheWarmSetting};
use cache_warm_machine::{
    CacheWarm, CacheWarmEffect, CacheWarmEvent, CacheWarmMachine, WarmCadence,
};
use collaboration_protocol::{EndpointRef, ProviderKind, SessionId, SessionRef};
use provider_session_machines::MonotonicInstant;
use router_clock::{ClockInstant, RuntimeClock};
use session_event_model::{InputId, SessionEvent, SessionState};
use state_machine_core::StateMachine;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_coordination_ports::keep_warm_tools::{HarnessKind, KeepWarmPolicyWire};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// The text of every warm prompt.
pub(crate) const WARM_PROMPT_TEXT: &str = "Cache warm: reply ok";

const CLAUDE_DEFAULT_CADENCE: WarmCadence = WarmCadence {
    every: Duration::from_secs(55 * 60),
    keep_warm_for: Duration::from_secs(8 * 3600),
};

/// The warm prompt was not sent: the session is busy, held, uncertain or gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WarmPromptRefused;

pub(crate) type WarmPromptFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), WarmPromptRefused>> + Send + 'a>>;

/// Sends the warm prompt to an idle session. It must refuse a busy session
/// and never steer, queue or cancel.
pub(crate) trait WarmPromptSubmitter: Send + Sync + 'static {
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        input_id: InputId,
    ) -> WarmPromptFuture<'_>;
}

pub(crate) struct ProviderCacheWarm {
    inner: Arc<WarmInner>,
}

struct WarmInner {
    endpoint: EndpointRef,
    harness: HarnessKind,
    fallback_cadence: Option<WarmCadence>,
    policy_resolver: OnceLock<Arc<dyn KeepWarmPolicyResolver>>,
    clock: Arc<dyn RuntimeClock>,
    submitter: Arc<dyn WarmPromptSubmitter>,
    shutdown: CancellationToken,
    stopped: AtomicBool,
    /// Each session's warm cell; the index lock covers lookup and insert.
    sessions: StdMutex<HashMap<String, Arc<StdMutex<SessionWarmCell>>>>,
    tasks: StdMutex<Vec<JoinHandle<()>>>,
}

/// One session's warm state, its resolved cadence, and its armed timer.
struct SessionWarmCell {
    run: WarmRun,
    state: CacheWarm,
    cadence: Option<WarmCadence>,
    last_turn_ended_at: Option<MonotonicInstant>,
    policy_epoch: u64,
    timer: Option<CancellationToken>,
}

impl SessionWarmCell {
    fn disarm(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.cancel();
        }
    }

    fn reset(&mut self, run: WarmRun) {
        self.disarm();
        self.run = run;
        self.state = CacheWarm::Cold {
            last_real_end: None,
        };
        self.cadence = None;
        self.last_turn_ended_at = None;
        self.policy_epoch = self.policy_epoch.wrapping_add(1);
    }
}

fn harness_for_provider(provider: ProviderKind) -> Option<HarnessKind> {
    match provider {
        ProviderKind::ClaudeCode => Some(HarnessKind::Claude),
        ProviderKind::Cursor => Some(HarnessKind::Cursor),
        ProviderKind::Antigravity => None,
    }
}

fn cadence_from_setting(setting: CacheWarmSetting) -> Option<WarmCadence> {
    setting.enabled.then(|| WarmCadence {
        every: Duration::from_secs(u64::from(setting.every_minutes) * 60),
        keep_warm_for: Duration::from_secs(u64::from(setting.for_hours) * 3600),
    })
}

fn cadence_from_wire(policy: KeepWarmPolicyWire) -> Option<WarmCadence> {
    match policy {
        KeepWarmPolicyWire::Disabled {} => None,
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            for_hours,
        } => Some(WarmCadence {
            every: Duration::from_secs(u64::from(every_minutes) * 60),
            keep_warm_for: Duration::from_secs(u64::from(for_hours) * 3600),
        }),
    }
}

impl ProviderCacheWarm {
    /// Standalone module for a Claude endpoint whose local setting is on; Cursor
    /// sessions and disabled settings get none unless Central D99 is active.
    pub(crate) fn for_provider(
        provider: ProviderKind,
        setting: Option<CacheWarmSetting>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
    ) -> Option<Arc<Self>> {
        let cadence = setting.and_then(cadence_from_setting)?;
        if provider != ProviderKind::ClaudeCode {
            return None;
        }
        Some(Self::construct(
            HarnessKind::Claude,
            Some(cadence),
            endpoint,
            clock,
            submitter,
        ))
    }

    /// Central-managed module for any provider with a D99 harness (`ClaudeCode` or `Cursor`).
    pub(crate) fn for_managed_provider(
        provider: ProviderKind,
        fallback_setting: Option<CacheWarmSetting>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
    ) -> Option<Arc<Self>> {
        let harness = harness_for_provider(provider)?;
        let fallback_cadence = match fallback_setting {
            Some(setting) => cadence_from_setting(setting),
            None if harness == HarnessKind::Claude => Some(CLAUDE_DEFAULT_CADENCE),
            None => None,
        };
        Some(Self::construct(
            harness,
            fallback_cadence,
            endpoint,
            clock,
            submitter,
        ))
    }

    fn construct(
        harness: HarnessKind,
        fallback_cadence: Option<WarmCadence>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(WarmInner {
                endpoint,
                harness,
                fallback_cadence,
                policy_resolver: OnceLock::new(),
                clock,
                submitter,
                shutdown: CancellationToken::new(),
                stopped: AtomicBool::new(false),
                sessions: StdMutex::new(HashMap::new()),
                tasks: StdMutex::new(Vec::new()),
            }),
        })
    }

    /// Installs the Central D99 policy resolver once `MessageSystem` starts.
    pub(crate) fn install_policy_resolver(&self, resolver: Arc<dyn KeepWarmPolicyResolver>) {
        let _ = self.inner.policy_resolver.set(resolver);
    }

    /// Re-evaluates all currently idle sessions after a local D99 override change commits.
    pub(crate) fn notify_policy_changed(&self) {
        let inner = &self.inner;
        if inner.stopped.load(Ordering::SeqCst) || inner.policy_resolver.get().is_none() {
            return;
        }
        let entries: Vec<(String, Arc<StdMutex<SessionWarmCell>>)> = lock(&inner.sessions)
            .iter()
            .map(|(id, cell)| (id.clone(), Arc::clone(cell)))
            .collect();
        for (session_id, cell_ref) in entries {
            let pending = {
                let mut cell = lock(&cell_ref);
                let (last_real_end, ended_at) = match (&cell.state, cell.last_turn_ended_at) {
                    (
                        CacheWarm::Cold {
                            last_real_end: Some(last_real_end),
                        }
                        | CacheWarm::Armed { last_real_end, .. },
                        Some(ended_at),
                    ) => (*last_real_end, ended_at),
                    _ => continue,
                };
                cell.disarm();
                cell.state = CacheWarm::Cold {
                    last_real_end: Some(last_real_end),
                };
                cell.policy_epoch = cell.policy_epoch.wrapping_add(1);
                (cell.run, cell.policy_epoch, ended_at, last_real_end)
            };
            inner.spawn_policy_resolve(session_id, pending.0, pending.1, pending.2, pending.3);
        }
    }

    /// Cancels every timer and waits for its task, so nothing can submit afterwards.
    pub(crate) async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.inner.stopped.store(true, Ordering::SeqCst);
        for cell in std::mem::take(&mut *lock(&self.inner.sessions)).into_values() {
            lock(&cell).disarm();
        }
        let tasks = std::mem::take(&mut *lock(&self.inner.tasks));
        for task in tasks {
            let _ = task.await;
        }
    }
}

/// Composes cache-warm observers for started managed endpoints (`ClaudeCode` and `Cursor`).
/// When `has_central` is true, attaches to every D99-eligible endpoint so Central overrides
/// can enable Cursor or adjust/disable Claude dynamically. Otherwise preserves standalone behavior.
pub(crate) fn compose_provider_cache_warms(
    endpoints: Vec<(ProviderKind, EndpointRef, Option<CacheWarmSetting>)>,
    has_central: bool,
    supervisor: Option<&Arc<crate::ExternalProviderSupervisor>>,
    store: Option<&Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>>,
    clock: Arc<dyn RuntimeClock>,
) -> Vec<Arc<ProviderCacheWarm>> {
    let (Some(supervisor), Some(store)) = (supervisor, store) else {
        return Vec::new();
    };
    let mut warms = Vec::new();
    for (provider, endpoint, setting) in endpoints {
        let submitter = Arc::new(SupervisorWarmPromptSubmitter::new(
            Arc::clone(supervisor),
            Arc::clone(store),
        ));
        let warm = if has_central {
            ProviderCacheWarm::for_managed_provider(
                provider,
                setting,
                endpoint.clone(),
                clock.clone(),
                submitter,
            )
        } else {
            ProviderCacheWarm::for_provider(
                provider,
                setting,
                endpoint.clone(),
                clock.clone(),
                submitter,
            )
        };
        if let Some(warm) = warm
            && supervisor.install_owner_snapshot_observer(&endpoint, warm.clone())
        {
            warms.push(warm);
        }
    }
    warms
}

impl ProviderCacheWarm {
    fn observe_live_event(&self, session_id: &str, run: WarmRun, event: &SessionEvent) {
        let inner = &self.inner;
        if inner.stopped.load(Ordering::SeqCst) {
            return;
        }
        match event {
            SessionEvent::InputAccepted { input_id, .. } => {
                let cell = inner.cell(session_id, run);
                let mut cell = lock(&cell);
                if cell.run == run {
                    let _ = inner.apply(
                        &mut cell,
                        session_id,
                        CacheWarmEvent::InputJoined {
                            input: input_id.clone(),
                        },
                    );
                }
            }
            SessionEvent::TurnStarted { input_id, .. } => {
                let cell = inner.cell(session_id, run);
                let mut cell = lock(&cell);
                if cell.run == run {
                    cell.policy_epoch = cell.policy_epoch.wrapping_add(1);
                    let _ = inner.apply(
                        &mut cell,
                        session_id,
                        CacheWarmEvent::TurnStarted {
                            input: Some(input_id.clone()),
                        },
                    );
                }
            }
            SessionEvent::TurnEnded { .. } => {
                let at = machine_instant(inner.clock.as_ref());
                let cell = inner.cell(session_id, run);
                let mut cell = lock(&cell);
                if cell.run != run {
                    return;
                }
                if inner.policy_resolver.get().is_some() {
                    let last_real_end = match &cell.state {
                        CacheWarm::Busy {
                            real,
                            last_real_end,
                            ..
                        } => {
                            if *real {
                                Some(at)
                            } else {
                                *last_real_end
                            }
                        }
                        CacheWarm::Cold { .. }
                        | CacheWarm::Armed { .. }
                        | CacheWarm::Warming { .. } => return,
                    };
                    cell.disarm();
                    cell.state = CacheWarm::Cold { last_real_end };
                    cell.last_turn_ended_at = Some(at);
                    cell.policy_epoch = cell.policy_epoch.wrapping_add(1);
                    let epoch = cell.policy_epoch;
                    drop(cell);
                    if let Some(last_real_end) = last_real_end {
                        inner.spawn_policy_resolve(
                            session_id.to_owned(),
                            run,
                            epoch,
                            at,
                            last_real_end,
                        );
                    }
                } else if let Some(cadence) = cell.cadence.or(inner.fallback_cadence) {
                    cell.last_turn_ended_at = Some(at);
                    let _ = inner.apply(
                        &mut cell,
                        session_id,
                        CacheWarmEvent::TurnEnded { at, cadence },
                    );
                } else {
                    cell.last_turn_ended_at = Some(at);
                    if let CacheWarm::Busy {
                        real,
                        last_real_end,
                        ..
                    } = &cell.state
                    {
                        let last = if *real { Some(at) } else { *last_real_end };
                        cell.state = CacheWarm::Cold {
                            last_real_end: last,
                        };
                    }
                }
            }
            SessionEvent::StateChanged {
                state: SessionState::Closed | SessionState::Unloaded,
            } => {
                let mut sessions = lock(&inner.sessions);
                if sessions
                    .get(session_id)
                    .is_some_and(|cell| lock(cell).run == run)
                    && let Some(cell) = sessions.remove(session_id)
                {
                    let mut cell = lock(&cell);
                    cell.policy_epoch = cell.policy_epoch.wrapping_add(1);
                    let _gone = inner.apply(&mut cell, session_id, CacheWarmEvent::SessionGone);
                }
            }
            _ => {}
        }
    }
}

impl crate::session_owner_door::SessionOwnerSnapshotObserver for ProviderCacheWarm {
    fn observe(
        &self,
        session: &str,
        previous: &provider_session_machines::session_owner::SessionSnapshot,
        current: &provider_session_machines::session_owner::SessionSnapshot,
    ) {
        use provider_session_machines::session_lifecycle_machine::SessionLifecycle;

        let SessionLifecycle::Live { generation } = current.lifecycle else {
            if let SessionLifecycle::Live { generation } = previous.lifecycle {
                self.observe_live_event(
                    session,
                    WarmRun {
                        owner: previous.owner,
                        generation,
                    },
                    &SessionEvent::StateChanged {
                        state: SessionState::Unloaded,
                    },
                );
            }
            return;
        };
        let run = WarmRun {
            owner: current.owner,
            generation,
        };
        if previous.last_live_turn != current.last_live_turn
            && let Some(last) = &current.last_live_turn
        {
            if previous
                .foreground
                .as_ref()
                .is_none_or(|foreground| foreground.turn != last.turn)
            {
                self.observe_live_event(
                    session,
                    run,
                    &SessionEvent::TurnStarted {
                        turn_id: last.turn.0.to_string(),
                        input_id: last.input.clone(),
                    },
                );
            }
            self.observe_live_event(
                session,
                run,
                &SessionEvent::TurnEnded {
                    turn_id: last.turn.0.to_string(),
                    outcome: last.outcome.clone(),
                },
            );
        }
        if previous.foreground != current.foreground
            && let Some(active) = &current.foreground
        {
            self.observe_live_event(
                session,
                run,
                &SessionEvent::TurnStarted {
                    turn_id: active.turn.0.to_string(),
                    input_id: active.input.clone(),
                },
            );
        }
        if previous.recent_steer != current.recent_steer
            && let Some(steer) = &current.recent_steer
        {
            self.observe_live_event(
                session,
                run,
                &SessionEvent::InputAccepted {
                    turn_id: steer.turn.0.to_string(),
                    input_id: steer.input.clone(),
                },
            );
        }
    }
}

impl WarmInner {
    fn cell(&self, session_id: &str, run: WarmRun) -> Arc<StdMutex<SessionWarmCell>> {
        let mut sessions = lock(&self.sessions);
        let cell = sessions.entry(session_id.to_owned()).or_insert_with(|| {
            Arc::new(StdMutex::new(SessionWarmCell {
                run,
                state: CacheWarm::Cold {
                    last_real_end: None,
                },
                cadence: None,
                last_turn_ended_at: None,
                policy_epoch: 0,
                timer: None,
            }))
        });
        let mut current = lock(cell);
        if current.run != run {
            current.reset(run);
        }
        Arc::clone(cell)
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
        ended_at: MonotonicInstant,
        last_real_end: MonotonicInstant,
    ) {
        let task = tokio::spawn(Arc::clone(self).resolve_and_arm(
            session_id,
            run,
            epoch,
            ended_at,
            last_real_end,
        ));
        self.record_task(task);
    }

    async fn resolve_effective_cadence(
        &self,
        session_id: &str,
        fallback: Option<WarmCadence>,
    ) -> Option<WarmCadence> {
        let Some(resolver) = self.policy_resolver.get() else {
            return fallback;
        };
        let Ok(session_id_value) = SessionId::try_from(session_id.to_owned()) else {
            return fallback;
        };
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id_value,
        };
        let resolved = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return None,
            resolved = resolver.resolve_policy(target, self.harness.clone()) => resolved,
        };
        match resolved {
            Some(policy) => cadence_from_wire(policy),
            None => fallback,
        }
    }

    async fn resolve_and_arm(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        epoch: u64,
        ended_at: MonotonicInstant,
        last_real_end: MonotonicInstant,
    ) {
        let prior_fallback = {
            let Some(cell_ref) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
                return;
            };
            let cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || cell.run != run || cell.policy_epoch != epoch
            {
                return;
            }
            cell.cadence.or(self.fallback_cadence)
        };
        let effective_cadence = self
            .resolve_effective_cadence(&session_id, prior_fallback)
            .await;
        let Some(cell_ref) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
            return;
        };
        let mut cell = lock(&cell_ref);
        if self.stopped.load(Ordering::SeqCst)
            || cell.run != run
            || cell.policy_epoch != epoch
            || !matches!(cell.state, CacheWarm::Cold { .. })
        {
            return;
        }
        cell.cadence = effective_cadence;
        let Some(cadence) = effective_cadence else {
            cell.disarm();
            return;
        };
        let now = machine_instant(self.clock.as_ref());
        if now.saturating_duration_since(last_real_end) >= cadence.keep_warm_for {
            cell.disarm();
            return;
        }
        let target_fire = ended_at.after(cadence.every);
        let fires_at = if target_fire.elapsed() < now.elapsed() {
            now
        } else {
            target_fire
        };
        cell.state = CacheWarm::Armed {
            last_real_end,
            fires_at,
        };
        self.arm_timer(
            &mut cell,
            &session_id,
            ClockInstant::ZERO.after(fires_at.elapsed()),
        );
    }

    fn apply(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        event: CacheWarmEvent,
    ) -> Option<InputId> {
        let Ok((next, effects)) = CacheWarmMachine::transition(&cell.state, event) else {
            return None;
        };
        cell.state = next;
        let mut submit = None;
        for effect in effects {
            match effect {
                CacheWarmEffect::ArmTimer { at } => {
                    self.arm_timer(cell, session_id, ClockInstant::ZERO.after(at.elapsed()));
                }
                CacheWarmEffect::Disarm => cell.disarm(),
                CacheWarmEffect::SubmitWarm { input } => submit = Some(input),
            }
        }
        submit
    }

    fn arm_timer(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        deadline: ClockInstant,
    ) {
        cell.disarm();
        let timer = CancellationToken::new();
        cell.timer = Some(timer.clone());
        let task = tokio::spawn(Arc::clone(self).run_timer(
            session_id.to_owned(),
            cell.run,
            cell.policy_epoch,
            timer,
            deadline,
        ));
        self.record_task(task);
    }

    async fn run_timer(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        epoch: u64,
        timer: CancellationToken,
        deadline: ClockInstant,
    ) {
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            () = timer.cancelled() => return,
            () = self.clock.sleep_until(deadline) => {}
        }
        // Re-verify Central D99 policy right before submitting so mid-idle disable
        // or cadence changes take effect before any warm prompt is sent.
        let refreshed_cadence = if self.policy_resolver.get().is_some() {
            let fallback = {
                let Some(cell_ref) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
                    return;
                };
                let cell = lock(&cell_ref);
                if self.stopped.load(Ordering::SeqCst)
                    || timer.is_cancelled()
                    || cell.run != run
                    || cell.policy_epoch != epoch
                {
                    return;
                }
                cell.cadence.or(self.fallback_cadence)
            };
            Some(self.resolve_effective_cadence(&session_id, fallback).await)
        } else {
            None
        };

        let input_id = {
            let Some(cell) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
                return;
            };
            let mut cell = lock(&cell);
            if self.stopped.load(Ordering::SeqCst)
                || timer.is_cancelled()
                || cell.run != run
                || cell.policy_epoch != epoch
            {
                return;
            }
            cell.timer = None;
            let active_cadence = match refreshed_cadence {
                Some(Some(cadence)) => {
                    cell.cadence = Some(cadence);
                    cadence
                }
                Some(None) => {
                    cell.cadence = None;
                    if let CacheWarm::Armed { last_real_end, .. } = cell.state {
                        cell.state = CacheWarm::Cold {
                            last_real_end: Some(last_real_end),
                        };
                    }
                    return;
                }
                None => match cell.cadence.or(self.fallback_cadence) {
                    Some(cadence) => cadence,
                    None => return,
                },
            };
            let now = machine_instant(self.clock.as_ref());
            // If a mid-idle cadence increase pushed the next warm prompt further out,
            // re-arm instead of firing early.
            if let (CacheWarm::Armed { last_real_end, .. }, Some(ended_at)) =
                (&cell.state, cell.last_turn_ended_at)
            {
                let next_allowed = ended_at.after(active_cadence.every);
                if now.saturating_duration_since(*last_real_end) < active_cadence.keep_warm_for
                    && now.elapsed() < next_allowed.elapsed()
                {
                    let last_real_end = *last_real_end;
                    cell.state = CacheWarm::Armed {
                        last_real_end,
                        fires_at: next_allowed,
                    };
                    self.arm_timer(
                        &mut cell,
                        &session_id,
                        ClockInstant::ZERO.after(next_allowed.elapsed()),
                    );
                    return;
                }
            }
            let event = CacheWarmEvent::TimerFired {
                input: InputId::generate(),
                at: now,
                cadence: active_cadence,
            };
            match self.apply(&mut cell, &session_id, event) {
                Some(input_id) => input_id,
                None => return,
            }
        };
        let Ok(session_id_value) = SessionId::try_from(session_id.clone()) else {
            return;
        };
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id_value,
        };
        let submitted = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            submitted = self.submitter.submit_warm_prompt(target, run, input_id) => submitted,
        };
        if submitted.is_err() {
            if let Some(cell) = lock(&self.sessions).get(&session_id).map(Arc::clone) {
                let mut cell = lock(&cell);
                if cell.run == run {
                    let _refused = self.apply(&mut cell, &session_id, CacheWarmEvent::WarmRefused);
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
