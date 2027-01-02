//! Run one pure provider session owner and execute its committed outbox.

use provider_session_machines::{
    SessionGeneration,
    session_owner::{
        AuthorizedWork, ModelAuthorization, OwnerAddress, OwnerDeadline, OwnerEffect, OwnerEvent,
        OwnerIncarnation, OwnerMailboxEvent, OwnerOutbox, PublicationBatch, PublicationFact,
        SessionOwnerCommand, SessionOwnerMachine, SessionOwnerRefusal, SessionOwnerRejection,
        SessionOwnerReply, SessionPublication, SessionSnapshot, SessionStoreRequest,
        SessionWireRequest, TurnDispatchMark,
    },
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, PoisonError, Weak},
};
use switchboard_harness_contracts::{ReplyAdmission, WorkReply};
use switchboard_harness_shared_mechanics::{
    CarrierReceiver, CarrierReply, CarrierSender, reply_carrier,
};
#[cfg(test)]
use tokio::sync::mpsc;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum OwnerMailboxUnavailable {
    #[error("session busy; send again")]
    Busy,
    #[error("the session owner stopped")]
    Stopped,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum OwnerTaskError {
    #[error("an executor needed by the session owner stopped")]
    ExecutorStopped,
}

#[derive(Debug)]
pub struct OwnerCommandRefusal {
    pub rejection: SessionOwnerRejection,
    pub snapshot: Box<SessionSnapshot>,
    /// True when the submission's cancellation fence tripped before owner admission.
    pub fenced: bool,
}

/// What a fenced submission must still hold when the owner takes it from its
/// mailbox: an uncancelled fence, and the model it was authorized for still
/// confirmed by this owner. Both are checked in the owner's own turn, so a
/// model change the owner committed first refuses a submission queued behind it.
pub(crate) struct SubmissionFence {
    pub(crate) cancelled: CancellationToken,
    pub(crate) model: ModelAuthorization,
}

struct Submission {
    address: OwnerAddress,
    command: SessionOwnerCommand,
    accepted: oneshot::Sender<Result<(), OwnerCommandRefusal>>,
    fence: Option<SubmissionFence>,
}

// The FIFO owns every submission. The weak link lets the task take a known
// cancellation early without keeping its caller alive after the FIFO closes.
#[derive(Default)]
struct CommandOrder {
    queued: usize,
    priority: Weak<Mutex<Option<Submission>>>,
}

fn cancels_known_input(snapshot: &SessionSnapshot, command: &SessionOwnerCommand) -> bool {
    let mut known = snapshot
        .queue
        .iter()
        .map(|entry| &entry.input)
        .chain(snapshot.foreground.iter())
        .chain(snapshot.provider_started_turn.iter());
    match command {
        SessionOwnerCommand::CancelTurn { generation, turn } => {
            known.any(|input| input.generation == *generation && input.turn == *turn)
        }
        SessionOwnerCommand::CancelOperation { target } => {
            known.any(|input| input.operation == *target)
        }
        SessionOwnerCommand::CancelQueued { generation, input } => {
            known.any(|entry| entry.generation == *generation && entry.input == *input)
        }
        _ => false,
    }
}

#[derive(Clone)]
pub struct SessionOwnerHandle {
    commands: Arc<Mutex<CommandOrder>>,
    completions: OwnerCompletionPort,
    snapshots: watch::Receiver<SessionSnapshot>,
}

impl SessionOwnerHandle {
    pub fn try_submit(
        &self,
        address: OwnerAddress,
        command: SessionOwnerCommand,
    ) -> Result<oneshot::Receiver<Result<(), OwnerCommandRefusal>>, OwnerMailboxUnavailable> {
        self.try_submit_with_fence(address, command, None)
    }

    pub(crate) fn try_submit_fenced(
        &self,
        address: OwnerAddress,
        command: SessionOwnerCommand,
        fence: SubmissionFence,
    ) -> Result<oneshot::Receiver<Result<(), OwnerCommandRefusal>>, OwnerMailboxUnavailable> {
        self.try_submit_with_fence(address, command, Some(fence))
    }

    fn try_submit_with_fence(
        &self,
        address: OwnerAddress,
        command: SessionOwnerCommand,
        fence: Option<SubmissionFence>,
    ) -> Result<oneshot::Receiver<Result<(), OwnerCommandRefusal>>, OwnerMailboxUnavailable> {
        let (accepted, decision) = oneshot::channel();
        let receipt = self
            .completions
            .carrier
            .reserve_inline(address)
            .ok_or(OwnerMailboxUnavailable::Stopped)?;
        let submission = Submission {
            address,
            command,
            accepted,
            fence,
        };
        let known_cancel = {
            let snapshot = self.snapshots.borrow();
            snapshot.owner == address && cancels_known_input(&snapshot, &submission.command)
        };
        let mut order = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        let ingress = if order.queued == 0 && known_cancel {
            let cancel = Arc::new(Mutex::new(Some(submission)));
            order.priority = Arc::downgrade(&cancel);
            OwnerIngress::PriorityCancel(cancel)
        } else {
            OwnerIngress::Command(submission)
        };
        order.queued += 1;
        receipt.send(ingress);
        Ok(decision)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "A closed carrier cannot confirm a fixture barrier"
    )]
    pub async fn drain_events_for_test(&self) {
        let owner = self.snapshots.borrow().owner;
        let (marker, reached) = oneshot::channel();
        self.completions
            .carrier
            .reserve_inline(owner)
            .expect("owner is running")
            .send(OwnerIngress::Marker(marker));
        reached.await.expect("owner reached event marker");
    }

    #[must_use]
    pub fn snapshots(&self) -> watch::Receiver<SessionSnapshot> {
        self.snapshots.clone()
    }

    #[must_use]
    pub fn completion_port(&self) -> OwnerCompletionPort {
        self.completions.clone()
    }
}

enum OwnerIngress {
    Event(OwnerEvent),
    Command(Submission),
    PriorityCancel(Arc<Mutex<Option<Submission>>>),
    #[cfg(any(test, feature = "test-support"))]
    Marker(oneshot::Sender<()>),
}

// The owner serializes settings. Only the current offer receives a weak
// handle to this wait, so a delayed writer cannot attach to a later one.
type WaitResource = Mutex<Option<Box<dyn Send>>>;

struct SettingWaitScope {
    resource: Arc<WaitResource>,
    enqueue: Option<OwnerDeadline>,
    wire: OwnerDeadline,
}

impl SettingWaitScope {
    fn for_effect(effect: &OwnerEffect) -> Option<Self> {
        let (enqueue, wire) = match effect {
            OwnerEffect::Authorize {
                authorization,
                work: AuthorizedWork::Setting { setting, .. },
            } => (
                Some(OwnerDeadline::Enqueue(authorization.clone())),
                OwnerDeadline::SettingWire(*setting),
            ),
            OwnerEffect::Wire(SessionWireRequest::RestoreModel { run, .. }) => {
                (None, OwnerDeadline::RestoreModel(*run))
            }
            OwnerEffect::Wire(SessionWireRequest::RestoreEffort { run, .. }) => {
                (None, OwnerDeadline::RestoreEffort(*run))
            }
            OwnerEffect::Wire(SessionWireRequest::RestoreMode { run, .. }) => {
                (None, OwnerDeadline::RestoreMode(*run))
            }
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff { run, .. }) => {
                (None, OwnerDeadline::RestoreFastOff(*run))
            }
            _ => return None,
        };
        Some(Self {
            resource: Arc::default(),
            enqueue,
            wire,
        })
    }

    fn active(&self, machine: &SessionOwnerMachine) -> bool {
        machine.has_pending_deadline(&self.wire)
            || self
                .enqueue
                .as_ref()
                .is_some_and(|d| machine.has_pending_deadline(d))
    }
}

#[derive(Clone)]
pub struct OwnerCompletionPort {
    wait: Weak<WaitResource>,
    carrier: CarrierSender<OwnerAddress, OwnerIngress>,
    // Set only on the task's own port after it closes external intake.
    draining: bool,
    #[cfg(any(test, feature = "test-support"))]
    next_effect_failure: Arc<std::sync::Mutex<std::sync::Weak<()>>>,
}

pub struct OwnerCompletion {
    wait: Weak<WaitResource>,
    reply: Option<CarrierReply<OwnerAddress, OwnerIngress>>,
}

const _: fn() = {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OwnerCompletion>
};

impl OwnerCompletionPort {
    /// Bind a reply to this owner before offering external work.
    pub fn reserve(&self, address: OwnerAddress) -> Result<OwnerCompletion, OwnerTaskError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.take_effect_failure() {
            return Err(OwnerTaskError::ExecutorStopped);
        }
        self.reserve_observation(address)
    }

    pub(crate) fn reserve_observation(
        &self,
        address: OwnerAddress,
    ) -> Result<OwnerCompletion, OwnerTaskError> {
        // An already accepted event must still issue its effects, including a save.
        // No asynchronous result can re-enter the owner once the FIFO is closed.
        let reply = self.carrier.reserve_inline(address);
        if reply.is_none() && !self.draining {
            return Err(OwnerTaskError::ExecutorStopped);
        }
        Ok(OwnerCompletion {
            reply,
            wait: self.wait.clone(),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn fail_next_effect_reservation(&self) -> Arc<()> {
        let guard = Arc::new(());
        *self
            .next_effect_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(&guard);
        guard
    }

    #[cfg(any(test, feature = "test-support"))]
    fn take_effect_failure(&self) -> bool {
        let mut armed = self
            .next_effect_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *armed).upgrade().is_some()
    }

    pub fn reserve_work_reply(&self, address: OwnerAddress) -> ReplyAdmission<WorkReply> {
        match self.reserve(address) {
            Ok(completion) => ReplyAdmission::Reserved(completion.map(owner_event_for_work_reply)),
            Err(OwnerTaskError::ExecutorStopped) => ReplyAdmission::OwnerStopped,
        }
    }

    /// Retired runs cannot enqueue new observations.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn send_stream(
        &self,
        address: OwnerAddress,
        event: OwnerEvent,
        retired: &CancellationToken,
    ) -> Result<(), OwnerTaskError> {
        self.send_lifecycle_observation(address, event, retired)
            .await
            .map_err(|_| OwnerTaskError::ExecutorStopped)
    }

    pub async fn send_lifecycle_observation(
        &self,
        address: OwnerAddress,
        event: OwnerEvent,
        retired: &CancellationToken,
    ) -> Result<(), switchboard_harness_contracts::EventRefusal> {
        self.carrier
            .send_stream(address, event, retired, OwnerIngress::Event)
            .await
    }
}

impl OwnerCompletion {
    pub fn send(self, event: OwnerEvent) {
        if let Some(reply) = self.reply {
            reply.send(OwnerIngress::Event(event));
        }
    }

    pub fn map<Reply>(
        self,
        convert: impl FnOnce(Reply) -> OwnerEvent + Send + 'static,
    ) -> switchboard_harness_contracts::LifecycleReply<Reply> {
        self.map_if(move |reply| Some(convert(reply)))
    }

    pub(crate) fn map_if<Reply>(
        self,
        convert: impl FnOnce(Reply) -> Option<OwnerEvent> + Send + 'static,
    ) -> switchboard_harness_contracts::LifecycleReply<Reply> {
        Box::new(OwnerReplyMapping {
            completion: self,
            convert,
        })
    }
}

struct OwnerReplyMapping<Convert> {
    completion: OwnerCompletion,
    convert: Convert,
}

impl<Reply, Convert> switchboard_harness_contracts::ReservedReply<Reply>
    for OwnerReplyMapping<Convert>
where
    Convert: FnOnce(Reply) -> Option<OwnerEvent> + Send,
{
    fn hold_while_waiting(&self, guard: Box<dyn Send>) {
        if let Some(resource) = self.completion.wait.upgrade() {
            *resource.lock().unwrap_or_else(PoisonError::into_inner) = Some(guard);
        }
    }

    fn send(self: Box<Self>, reply: Reply) {
        let Self {
            completion,
            convert,
        } = *self;
        if let Some(event) = convert(reply) {
            completion.send(event);
        }
    }
}

fn owner_event_for_work_reply(reply: WorkReply) -> OwnerEvent {
    match reply {
        WorkReply::Dispatch(result) => OwnerEvent::Dispatch(result),
        WorkReply::ConnectionLost => OwnerEvent::ConnectionLost,
    }
}

/// Effect offers are synchronous. An executor reserves completions before
/// accepting work it will carry out separately. Synchronous results such as
/// revoke are returned directly and reduced before reading another command.
pub trait SessionOwnerPorts {
    fn execute(
        &mut self,
        address: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError>;

    fn execute_dispatch_mark(
        &mut self,
        address: OwnerAddress,
        mark: TurnDispatchMark,
        _deadline: ClockInstant,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        self.execute(
            address,
            OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark)),
            completions,
            caller_wakes,
        )
    }
}

/// Prepared caller deliveries for one reduction, in effect order.
pub struct OwnerCallerWakes {
    pub(crate) settings: Option<provider_session_machines::EffectiveProviderSettings>,
    deliveries: Vec<Box<dyn FnOnce(bool) + Send>>,
}

impl OwnerCallerWakes {
    fn new() -> Self {
        Self {
            deliveries: Vec::new(),
            settings: None,
        }
    }

    /// Prepare a result. An unpublished reduction closes the reply channel.
    pub fn send<T: Send + 'static>(&mut self, sender: oneshot::Sender<T>, value: T) {
        self.send_or_recover(sender, value, drop);
    }

    /// Prepare a result, or return its sender to its owner if publication fails.
    pub(crate) fn send_or_recover<T: Send + 'static>(
        &mut self,
        sender: oneshot::Sender<T>,
        value: T,
        recover: impl FnOnce(oneshot::Sender<T>) + Send + 'static,
    ) {
        self.deliveries.push(Box::new(move |published| {
            if published {
                let _caller_gone = sender.send(value);
            } else {
                recover(sender);
            }
        }));
    }

    #[cfg(test)]
    fn observe_send(&mut self, observe: impl FnOnce() + Send + 'static) {
        self.deliveries.push(Box::new(move |published| {
            if published {
                observe();
            }
        }));
    }

    fn publish(mut self) {
        for delivery in self.deliveries.drain(..) {
            delivery(true);
        }
    }
}

impl Drop for OwnerCallerWakes {
    fn drop(&mut self) {
        for delivery in self.deliveries.drain(..) {
            delivery(false);
        }
    }
}

struct DueDeadline {
    alarm: ArmedDeadline,
    messages: usize,
}

struct ArmedDeadline {
    address: OwnerAddress,
    deadline: OwnerDeadline,
}

/// Authoritative session-run lifecycle events emitted directly by `SessionOwnerTask`
/// before waking callers so approval binding and close handling follow exact run identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OwnerApprovalLifecycleEvent {
    RunActivated {
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    },
    RunClosed {
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    },
}

type LifecycleObserverFn = Arc<dyn Fn(OwnerApprovalLifecycleEvent) + Send + Sync>;

/// A caller is never told an outcome before a reader can see the state that produced it.
pub struct SessionOwnerTask {
    setting_wait: Option<SettingWaitScope>,
    retirement: CancellationToken,
    machine: SessionOwnerMachine,
    commands: Arc<Mutex<CommandOrder>>,
    completion_port: OwnerCompletionPort,
    completions: CarrierReceiver<OwnerAddress, OwnerIngress>,
    snapshots: watch::Sender<SessionSnapshot>,
    deadlines: BTreeMap<ClockInstant, VecDeque<ArmedDeadline>>,
    clock: Arc<dyn RuntimeClock>,
    lifecycle_observer: Option<LifecycleObserverFn>,
    last_active_generation: Option<SessionGeneration>,
}

impl SessionOwnerTask {
    pub fn new(address: OwnerAddress, clock: Arc<dyn RuntimeClock>) -> (Self, SessionOwnerHandle) {
        let machine = SessionOwnerMachine::new(address);
        let commands = Arc::new(Mutex::new(CommandOrder::default()));
        let (carrier, completions) = reply_carrier();
        let completion_port = OwnerCompletionPort {
            wait: Weak::new(),
            carrier,
            draining: false,
            #[cfg(any(test, feature = "test-support"))]
            next_effect_failure: Arc::default(),
        };
        let (snapshots, snapshot_rx) = watch::channel(machine.snapshot());
        let task = Self {
            setting_wait: None,
            retirement: CancellationToken::new(),
            machine,
            commands: commands.clone(),
            completion_port: completion_port.clone(),
            completions,
            snapshots,
            deadlines: BTreeMap::new(),
            clock,
            lifecycle_observer: None,
            last_active_generation: None,
        };
        let handle = SessionOwnerHandle {
            commands,
            completions: completion_port,
            snapshots: snapshot_rx,
        };
        (task, handle)
    }

    pub(crate) fn retirement(&self) -> CancellationToken {
        self.retirement.clone()
    }
    #[must_use]
    pub(crate) fn with_lifecycle_observer(
        mut self,
        observer: impl Fn(OwnerApprovalLifecycleEvent) + Send + Sync + 'static,
    ) -> Self {
        self.lifecycle_observer = Some(Arc::new(observer));
        self
    }
}

async fn wait_for_deadline(clock: &dyn RuntimeClock, at: Option<ClockInstant>) {
    if let Some(at) = at {
        clock.sleep_until(at).await;
    } else {
        std::future::pending().await
    }
}

#[cfg(test)]
#[path = "session_owner_task_test.rs"]
mod tests;

#[cfg(test)]
#[path = "session_owner_carrier_test.rs"]
mod carrier_tests;

#[path = "lifecycle/owner_mailbox_loop.rs"]
mod owner_mailbox_loop;
