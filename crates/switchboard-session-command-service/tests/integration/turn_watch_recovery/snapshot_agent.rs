//! The command owner and log run normally. The test controls the interval
//! between a durable turn end and publication of the corresponding snapshot.
use crate::support::{
    command_rig::{MACHINE, Rig},
    made_up_agent::MadeUpAgent,
};
use router_clock::ManualClock;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;
use switchboard_session_command_service::{
    AgentLiveState, AgentPrompt, CommandAgentPort, CommandSender, CommandServiceParts, CommandStep,
    CommandStepProbe, CompactOutcome, ControlOutcome, ForkOutcome, PlacementOutcome, PortCall,
    RestoreOutcome, SavedAdmission, SavedSessionCommand, SessionCommandService, SessionControl,
    StopOutcome, TurnEndWatches,
};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{CommandRefusalCode, ItemId, TurnId};
use tokio::sync::Notify;
use workspace_ids::PersonId;

pub(super) const BUDGET: Duration = Duration::from_secs(5);

pub(super) struct SnapshotAgent {
    inner: Arc<MadeUpAgent>,
    clock: Arc<ManualClock>,
    reattach: Option<TurnEndWatches>,
    pub(super) requests: AtomicUsize,
    pub(super) subscribed: Notify,
    awaiting_initial_read: AtomicBool,
    pub(super) initial_read: Notify,
    pub(super) settling: Notify,
    pub(super) published: Notify,
    pub(super) expired: Notify,
}

impl SnapshotAgent {
    pub(super) fn install(rig: &mut Rig, run: &str, reattach: Option<TurnEndWatches>) -> Arc<Self> {
        let agent = Arc::new(Self {
            inner: rig.agent.clone(),
            clock: rig.clock.clone(),
            reattach,
            requests: AtomicUsize::default(),
            subscribed: Notify::new(),
            awaiting_initial_read: AtomicBool::default(),
            initial_read: Notify::new(),
            settling: Notify::new(),
            published: Notify::new(),
            expired: Notify::new(),
        });
        rig.service = SessionCommandService::new(CommandServiceParts {
            writer: rig.writer.clone(),
            directory: rig.directory.clone(),
            gate: rig.gate.clone(),
            agent: agent.clone(),
            central: rig.central.clone(),
            clock: rig.clock.clone(),
            machine_id: MACHINE.parse().expect("machine"),
            router_run_id: run.parse().expect("run"),
            limits: Default::default(),
            steps: agent.clone(),
        });
        agent
    }

    pub(super) fn expect_missing_head(&self) {
        assert!(self.awaiting_initial_read.swap(false, Ordering::SeqCst));
    }
}

impl CommandStepProbe for SnapshotAgent {
    fn reached(&self, step: CommandStep) {
        if step == CommandStep::TurnEndSubscribed {
            self.awaiting_initial_read.store(true, Ordering::SeqCst);
            self.subscribed.notify_one();
        }
    }
}

impl CommandAgentPort for SnapshotAgent {
    fn ensure_turn_end_watch(&self, session: &SessionLogKey) {
        self.requests.fetch_add(1, Ordering::SeqCst);
        if let Some(watch) = &self.reattach {
            watch.watch(session);
        }
    }

    fn live_state<'a>(&'a self, key: &'a SessionLogKey) -> PortCall<'a, Option<AgentLiveState>> {
        if self.awaiting_initial_read.swap(false, Ordering::SeqCst) {
            self.initial_read.notify_one();
        }
        self.inner.live_state(key)
    }

    fn live_state_after_turn_end<'a>(
        &'a self,
        key: &'a SessionLogKey,
        ended: &'a TurnId,
    ) -> PortCall<'a, Option<AgentLiveState>> {
        Box::pin(async move {
            if self.inner.running().as_ref() == Some(ended) {
                self.settling.notify_one();
                if router_clock::timeout(&*self.clock, BUDGET, self.published.notified())
                    .await
                    .is_err()
                {
                    self.expired.notify_one();
                }
            }
            self.inner.live_state(key).await
        })
    }

    fn check_saved_state<'a>(
        &'a self,
        key: &'a SessionLogKey,
        command: SavedSessionCommand,
    ) -> PortCall<'a, Result<(SavedAdmission, u64), CommandRefusalCode>> {
        self.inner.check_saved_state(key, command)
    }

    fn start_turn<'a>(
        &'a self,
        key: &'a SessionLogKey,
        turn: &'a TurnId,
        prompt: &'a AgentPrompt,
    ) -> PortCall<'a, PlacementOutcome> {
        self.inner.start_turn(key, turn, prompt)
    }

    fn steer_turn<'a>(
        &'a self,
        key: &'a SessionLogKey,
        turn: &'a TurnId,
        prompt: &'a AgentPrompt,
    ) -> PortCall<'a, PlacementOutcome> {
        self.inner.steer_turn(key, turn, prompt)
    }

    fn compact_session<'a>(
        &'a self,
        key: &'a SessionLogKey,
        turn: &'a TurnId,
        sender: CommandSender,
    ) -> PortCall<'a, CompactOutcome> {
        self.inner.compact_session(key, turn, sender)
    }

    fn save_control<'a>(
        &'a self,
        key: &'a SessionLogKey,
        change: SessionControl,
    ) -> PortCall<'a, ControlOutcome> {
        self.inner.save_control(key, change)
    }

    fn interrupt_turn<'a>(
        &'a self,
        key: &'a SessionLogKey,
        turn: &'a TurnId,
    ) -> PortCall<'a, StopOutcome> {
        self.inner.interrupt_turn(key, turn)
    }

    fn restore_session<'a>(&'a self, key: &'a SessionLogKey) -> PortCall<'a, RestoreOutcome> {
        self.inner.restore_session(key)
    }

    fn fork_session<'a>(
        &'a self,
        person: &'a PersonId,
        key: &'a SessionLogKey,
        cut: Option<&'a ItemId>,
    ) -> PortCall<'a, ForkOutcome> {
        self.inner.fork_session(person, key, cut)
    }
}
