//! The command owner and log run normally. The test controls the interval
//! between a durable turn end and publication of the corresponding snapshot.
use crate::support::{
    command_rig::{MACHINE, Rig},
    made_up_agent::MadeUpAgent,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;
use switchboard_session_command_service::{
    AgentLiveState, AgentPrompt, CommandAgentPort, CommandSender, CommandServiceParts, CommandStep,
    CommandStepProbe, CompactOutcome, ControlOutcome, ForkOutcome, PlacementOutcome, PortCall,
    RestoreOutcome, SavedAdmission, SavedSessionCommand, SessionCommandService, SessionControl,
    StopOutcome, TurnEndWatches, TurnEnding,
};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{CommandRefusalCode, ItemId, TurnId};
use tokio::sync::{Notify, watch};
use workspace_ids::PersonId;

pub(super) const BUDGET: Duration = Duration::from_secs(5);

struct SnapshotWait {
    inner: Arc<MadeUpAgent>,
    ended: TurnId,
    expired: Arc<Notify>,
}

impl SnapshotWait {
    fn still_running(&self) -> bool {
        self.inner.running().as_ref() == Some(&self.ended)
    }
}

impl Drop for SnapshotWait {
    fn drop(&mut self) {
        if self.still_running() {
            self.expired.notify_one();
        }
    }
}

pub(super) struct SnapshotAgent {
    inner: Arc<MadeUpAgent>,
    reattach: Option<TurnEndWatches>,
    pub(super) requests: AtomicUsize,
    pub(super) subscribed: Notify,
    awaiting_initial_read: AtomicBool,
    pub(super) initial_read: Notify,
    pub(super) settling: Notify,
    published: watch::Sender<u64>,
    pub(super) expired: Arc<Notify>,
}

impl SnapshotAgent {
    pub(super) fn install(rig: &mut Rig, run: &str, reattach: Option<TurnEndWatches>) -> Arc<Self> {
        let agent = Arc::new(Self {
            inner: rig.agent.clone(),
            reattach,
            requests: AtomicUsize::default(),
            subscribed: Notify::new(),
            awaiting_initial_read: AtomicBool::default(),
            initial_read: Notify::new(),
            settling: Notify::new(),
            published: watch::channel(0).0,
            expired: Arc::new(Notify::new()),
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

    pub(super) fn publish_end(&self, ending: TurnEnding) {
        if ending == TurnEnding::Cancelled {
            self.inner.begin_external_stop();
        }
        let id = self.inner.end_turn().expect("active turn");
        if ending == TurnEnding::Failed {
            self.inner.remember_end(id, ending);
        }
        self.published.send_modify(|version| *version += 1);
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

    fn subscribe_turn_settled(
        &self,
        _key: &SessionLogKey,
        ended: &TurnId,
    ) -> Option<PortCall<'static, ()>> {
        let mut updates = self.published.subscribe();
        let wait = SnapshotWait {
            inner: self.inner.clone(),
            ended: ended.clone(),
            expired: self.expired.clone(),
        };
        if wait.still_running() {
            self.settling.notify_one();
        }
        Some(Box::pin(async move {
            let _ = updates.wait_for(|_| !wait.still_running()).await;
        }))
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
