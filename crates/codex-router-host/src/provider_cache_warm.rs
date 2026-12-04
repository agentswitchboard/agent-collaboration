//! Host adapter keeping managed provider prompt caches warm while sessions sit idle.
//!
//! Pure policy, epoch, fallback, coalescing, and remote-poll scheduling live in
//! `provider_session_machines::cache_warm_policy::CacheWarmPolicyCell` (and standalone
//! local behavior uses `cache_warm_machine::CacheWarmMachine`). This module only adapts
//! Host snapshot observation, timers on the injected `RuntimeClock`, bounded Central
//! policy lookups, and fenced prompt submission.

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
use provider_session_machines::{
    MonotonicInstant,
    cache_warm_policy::{
        CacheWarmPolicyCell, PolicyWarmCadence, WarmFireDecision, WarmScheduleDecision,
        WarmTimerKind,
    },
};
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
use switchboard_message_system::keep_warm_tool_port::KeepWarmChangeNotice;
use tokio::{sync::Semaphore, task::JoinHandle};
use tokio_util::sync::CancellationToken;

/// The text of every warm prompt.
pub(crate) const WARM_PROMPT_TEXT: &str = "Cache warm: reply ok";

/// Caps concurrent Central keep-warm lookups per warm owner so refresh bursts
/// cannot saturate the shared 8-slot machine-link Central call lane.
const MAX_CONCURRENT_POLICY_RESOLVES: usize = 2;

const CLAUDE_DEFAULT_POLICY_CADENCE: PolicyWarmCadence = PolicyWarmCadence {
    every: Duration::from_secs(55 * 60),
    keep_warm_for: Duration::from_secs(8 * 3600),
};

/// The warm prompt was not sent: the session is busy, held, uncertain, fenced, or gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WarmPromptRefused;

pub(crate) type WarmPromptFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), WarmPromptRefused>> + Send + 'a>>;

/// Sends the warm prompt to an idle session. Must refuse busy sessions and honour `fence`.
pub(crate) trait WarmPromptSubmitter: Send + Sync + 'static {
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        input_id: InputId,
        fence: CancellationToken,
    ) -> WarmPromptFuture<'_>;
}

pub(crate) struct ProviderCacheWarm {
    inner: Arc<WarmInner>,
}

struct WarmInner {
    endpoint: EndpointRef,
    harness: HarnessKind,
    standalone_cadence: Option<WarmCadence>,
    managed_fallback: Option<PolicyWarmCadence>,
    policy_resolver: OnceLock<Arc<dyn KeepWarmPolicyResolver>>,
    resolve_permits: Arc<Semaphore>,
    clock: Arc<dyn RuntimeClock>,
    submitter: Arc<dyn WarmPromptSubmitter>,
    shutdown: CancellationToken,
    stopped: AtomicBool,
    sessions: StdMutex<HashMap<String, Arc<StdMutex<SessionWarmCell>>>>,
    tasks: StdMutex<Vec<JoinHandle<()>>>,
}

/// Per-session adapter state pairing either standalone `CacheWarm` or managed `CacheWarmPolicyCell`
/// with its live timer and in-flight submission fence token.
struct SessionWarmCell {
    run: WarmRun,
    standalone: CacheWarm,
    managed: CacheWarmPolicyCell,
    timer: Option<CancellationToken>,
    submit_fence: Option<CancellationToken>,
}

impl SessionWarmCell {
    fn new(run: WarmRun, fallback: Option<PolicyWarmCadence>) -> Self {
        Self {
            run,
            standalone: CacheWarm::Cold {
                last_real_end: None,
            },
            managed: CacheWarmPolicyCell::new(fallback),
            timer: None,
            submit_fence: None,
        }
    }

    fn disarm(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.cancel();
        }
    }

    fn cancel_submit_fence(&mut self) {
        if let Some(fence) = self.submit_fence.take() {
            fence.cancel();
        }
    }

    fn reset(&mut self, run: WarmRun) {
        self.disarm();
        self.cancel_submit_fence();
        self.run = run;
        self.standalone = CacheWarm::Cold {
            last_real_end: None,
        };
        self.managed.reset();
    }
}

fn harness_for_provider(provider: ProviderKind) -> Option<HarnessKind> {
    match provider {
        ProviderKind::ClaudeCode => Some(HarnessKind::Claude),
        ProviderKind::Cursor => Some(HarnessKind::Cursor),
        ProviderKind::Antigravity => None,
    }
}

fn standalone_cadence_from_setting(setting: CacheWarmSetting) -> Option<WarmCadence> {
    setting.enabled.then(|| WarmCadence {
        every: Duration::from_secs(u64::from(setting.every_minutes) * 60),
        keep_warm_for: Duration::from_secs(u64::from(setting.for_hours) * 3600),
    })
}

fn policy_cadence_from_setting(setting: CacheWarmSetting) -> Option<PolicyWarmCadence> {
    setting.enabled.then(|| PolicyWarmCadence {
        every: Duration::from_secs(u64::from(setting.every_minutes) * 60),
        keep_warm_for: Duration::from_secs(u64::from(setting.for_hours) * 3600),
    })
}

fn policy_cadence_from_wire(policy: KeepWarmPolicyWire) -> Option<PolicyWarmCadence> {
    match policy {
        KeepWarmPolicyWire::Disabled {} => None,
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            for_hours,
        } => Some(PolicyWarmCadence {
            every: Duration::from_secs(u64::from(every_minutes) * 60),
            keep_warm_for: Duration::from_secs(u64::from(for_hours) * 3600),
        }),
    }
}

impl ProviderCacheWarm {
    /// Standalone module for a Claude endpoint whose local setting is on.
    pub(crate) fn for_provider(
        provider: ProviderKind,
        setting: Option<CacheWarmSetting>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
    ) -> Option<Arc<Self>> {
        let cadence = setting.and_then(standalone_cadence_from_setting)?;
        if provider != ProviderKind::ClaudeCode {
            return None;
        }
        Some(Self::construct(
            HarnessKind::Claude,
            Some(cadence),
            Some(PolicyWarmCadence {
                every: cadence.every,
                keep_warm_for: cadence.keep_warm_for,
            }),
            endpoint,
            clock,
            submitter,
        ))
    }

    /// Central-managed module for any provider with a keep-warm harness (`ClaudeCode` or `Cursor`).
    pub(crate) fn for_managed_provider(
        provider: ProviderKind,
        fallback_setting: Option<CacheWarmSetting>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
    ) -> Option<Arc<Self>> {
        let harness = harness_for_provider(provider)?;
        let standalone_cadence = fallback_setting.and_then(standalone_cadence_from_setting);
        let managed_fallback = match fallback_setting {
            Some(setting) => policy_cadence_from_setting(setting),
            None if harness == HarnessKind::Claude => Some(CLAUDE_DEFAULT_POLICY_CADENCE),
            None => None,
        };
        Some(Self::construct(
            harness,
            standalone_cadence,
            managed_fallback,
            endpoint,
            clock,
            submitter,
        ))
    }

    fn construct(
        harness: HarnessKind,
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
                clock,
                submitter,
                shutdown: CancellationToken::new(),
                stopped: AtomicBool::new(false),
                sessions: StdMutex::new(HashMap::new()),
                tasks: StdMutex::new(Vec::new()),
            }),
        })
    }

    /// Installs the Central policy resolver once `MessageSystem` starts.
    pub(crate) fn install_policy_resolver(&self, resolver: Arc<dyn KeepWarmPolicyResolver>) {
        let _ = self.inner.policy_resolver.set(resolver);
    }

    /// Coalesced refresh after a local override change commits on this Mac.
    /// Skips observers whose harness does not match the mutated override.
    pub(crate) fn notify_policy_changed(&self, notice: &KeepWarmChangeNotice) {
        let inner = &self.inner;
        if inner.stopped.load(Ordering::SeqCst)
            || inner.policy_resolver.get().is_none()
            || notice.harness != inner.harness
        {
            return;
        }
        let entries: Vec<(String, Arc<StdMutex<SessionWarmCell>>)> = lock(&inner.sessions)
            .iter()
            .map(|(id, cell)| (id.clone(), Arc::clone(cell)))
            .collect();
        for (session_id, cell_ref) in entries {
            let mut cell = lock(&cell_ref);
            let outcome = cell.managed.request_policy_refresh();
            if outcome.cancel_submit_fence {
                cell.cancel_submit_fence();
            }
            if let Some(epoch) = outcome.spawn_resolve_epoch {
                cell.disarm();
                let run = cell.run;
                drop(cell);
                inner.spawn_policy_resolve(session_id, run, epoch);
            }
        }
    }

    /// Cancels every timer, submit fence, and task, so nothing can submit afterwards.
    pub(crate) async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.inner.stopped.store(true, Ordering::SeqCst);
        for cell in std::mem::take(&mut *lock(&self.inner.sessions)).into_values() {
            let mut cell = lock(&cell);
            cell.disarm();
            cell.cancel_submit_fence();
        }
        let tasks = std::mem::take(&mut *lock(&self.inner.tasks));
        for task in tasks {
            let _ = task.await;
        }
    }
}

/// Composes cache-warm observers for started managed endpoints (`ClaudeCode` and `Cursor`).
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
                        drop(cell);
                        inner.spawn_policy_resolve(session_id.to_owned(), run, epoch);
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
                let mut sessions = lock(&inner.sessions);
                if sessions
                    .get(session_id)
                    .is_some_and(|cell| lock(cell).run == run)
                    && let Some(cell) = sessions.remove(session_id)
                {
                    let mut cell = lock(&cell);
                    cell.disarm();
                    cell.cancel_submit_fence();
                    cell.managed.session_gone();
                    let _ =
                        inner.apply_standalone(&mut cell, session_id, CacheWarmEvent::SessionGone);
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

    fn record_task(&self, task: JoinHandle<()>) {
        let mut tasks = lock(&self.tasks);
        tasks.retain(|existing| !existing.is_finished());
        tasks.push(task);
    }

    fn spawn_policy_resolve(self: &Arc<Self>, session_id: String, run: WarmRun, epoch: u64) {
        let task = tokio::spawn(Arc::clone(self).run_policy_resolve(session_id, run, epoch));
        self.record_task(task);
    }

    async fn fetch_central_policy(&self, session_id: &str) -> Option<Option<PolicyWarmCadence>> {
        let resolver = self.policy_resolver.get()?;
        let session_id_value = SessionId::try_from(session_id.to_owned()).ok()?;
        let _permit = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return None,
            acquired = self.resolve_permits.acquire() => acquired.ok()?,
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
        resolved.map(policy_cadence_from_wire)
    }

    async fn run_policy_resolve(self: Arc<Self>, session_id: String, run: WarmRun, mut epoch: u64) {
        loop {
            let resolved = self.fetch_central_policy(&session_id).await;
            let follow_up = {
                let Some(cell_ref) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
                    return;
                };
                let mut cell = lock(&cell_ref);
                if self.stopped.load(Ordering::SeqCst) || cell.run != run {
                    return;
                }
                let now = machine_instant(self.clock.as_ref());
                let (decision, follow_up) = cell
                    .managed
                    .apply_resolved_policy(epoch, now, resolved, true);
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
                follow_up
            };
            match follow_up {
                Some(next_epoch) => epoch = next_epoch,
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
        let timer = CancellationToken::new();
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
        let resolved = self.fetch_central_policy(&session_id).await;
        let submission = {
            let Some(cell_ref) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
                return;
            };
            let mut cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || timer.is_cancelled() || cell.run != run {
                return;
            }
            cell.timer = None;
            let now = machine_instant(self.clock.as_ref());
            match kind {
                WarmTimerKind::PollPolicy => {
                    match cell.managed.evaluate_poll_timer(epoch, now, resolved, true) {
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
                    resolved,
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
                        let fence = self.shutdown.child_token();
                        cell.submit_fence = Some(fence.clone());
                        Some((input, fence))
                    }
                },
            }
        };
        let Some((input_id, fence)) = submission else {
            return;
        };
        self.submit_warm(&session_id, run, input_id, fence, true)
            .await;
    }

    fn apply_standalone(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        event: CacheWarmEvent,
    ) -> Option<InputId> {
        let Ok((next, effects)) = CacheWarmMachine::transition(&cell.standalone, event) else {
            return None;
        };
        cell.standalone = next;
        let mut submit = None;
        for effect in effects {
            match effect {
                CacheWarmEffect::ArmTimer { at } => {
                    cell.disarm();
                    let timer = CancellationToken::new();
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
            let Some(cell_ref) = lock(&self.sessions).get(&session_id).map(Arc::clone) else {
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
                    let fence = self.shutdown.child_token();
                    cell.submit_fence = Some(fence.clone());
                    (input, fence)
                })
        };
        let Some((input_id, fence)) = submission else {
            return;
        };
        self.submit_warm(&session_id, run, input_id, fence, false)
            .await;
    }

    async fn submit_warm(
        self: &Arc<Self>,
        session_id: &str,
        run: WarmRun,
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
            () = fence.cancelled() => Err(WarmPromptRefused),
            submitted = self.submitter.submit_warm_prompt(target, run, input_id, fence.clone()) => submitted,
        };
        if let Some(cell_ref) = lock(&self.sessions).get(session_id).map(Arc::clone) {
            let mut cell = lock(&cell_ref);
            if cell.run == run {
                cell.submit_fence = None;
                if submitted.is_err() {
                    if managed {
                        cell.managed.warm_refused();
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
