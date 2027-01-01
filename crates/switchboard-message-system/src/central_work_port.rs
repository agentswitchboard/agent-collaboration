//! Typed session and approval calls through the message system's current generation.

use crate::machine_change_notice_driver::{KeepWarmPushWake, MachineChangeNoticePort};
use central_link_protocol::{
    LinkCallRefusal, MacWorkCall, MacWorkReply, MacWorkRpc, ReconnectCatchUpRpc,
};
use router_clock::ClockInstant;
use std::time::Duration;
use switchboard_central_link::{
    central_call_lane::{
        CallAdmissionRefusal, CallSettlement, CentralCallHandle, CentralCallSubmission,
    },
    link_policy::LinkStatus,
};
use switchboard_machine_enrollment::{CredentialStore as _, EnrollmentEnd, EnrollmentMetadata};
use switchboard_machine_enrollment_store::MachineEnrollmentStore;
use tokio::sync::watch;

use crate::{MessageSystemObservation, MessageSystemReason, MessageSystemStatus, State};

pub use switchboard_central_link::central_call_lane::RegisteredWorkLink;
pub use switchboard_central_link::central_call_lane::{CallEnding, CallNotReached};
pub use switchboard_central_link::lease_source::WorkLinkEnrollment;

/// The five ways a Central work call can end.
pub enum CentralWorkOutcome<Reply> {
    Answered(Reply),
    RefusedByCentral(LinkCallRefusal),
    RefusedByLink(CentralWorkRefusal),
    NotReached(CallNotReached),
    AnswerLost(CallEnding),
}

/// A link refusal captures the state and reason from the submission turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CentralWorkRefusal {
    pub status: CentralWorkRefusalStatus,
    pub reason: MessageSystemReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralWorkRefusalStatus {
    LinkChanged,
    Starting,
    Connecting,
    Registering,
    Restarting,
    RegistrationFailed,
    Fault,
    EnrollmentUnreadable,
    NotEnrolled,
    EnrollmentEnded,
    EnrollmentMismatch,
    RunRetired,
    Stopping,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralWorkNextMove {
    Wait,
    EnrollThisMac,
    EnrollThisMacAgain,
    NoneForThisRun,
}

impl CentralWorkRefusal {
    #[must_use]
    pub const fn valid_move(self) -> CentralWorkNextMove {
        use CentralWorkRefusalStatus as Status;

        match self.status {
            Status::Starting
            | Status::LinkChanged
            | Status::Connecting
            | Status::Registering
            | Status::Restarting
            | Status::RegistrationFailed
            | Status::Fault
            | Status::EnrollmentUnreadable => CentralWorkNextMove::Wait,
            Status::NotEnrolled => CentralWorkNextMove::EnrollThisMac,
            Status::EnrollmentEnded | Status::EnrollmentMismatch => {
                CentralWorkNextMove::EnrollThisMacAgain
            }
            Status::RunRetired | Status::Stopping | Status::Stopped => {
                CentralWorkNextMove::NoneForThisRun
            }
        }
    }

    fn from_gate(gate: CallAdmissionRefusal) -> Self {
        use CentralWorkRefusalStatus as Status;
        let status = match gate {
            // Retirement closes this socket. Only the link status can retire the run.
            CallAdmissionRefusal::LinkMismatch | CallAdmissionRefusal::RunRetiring => {
                Status::LinkChanged
            }
            CallAdmissionRefusal::Unavailable => Status::Connecting,
            CallAdmissionRefusal::EnrollmentEnded => {
                return Self {
                    status: Status::EnrollmentEnded,
                    reason: MessageSystemReason::EnrollmentEndingPending,
                };
            }
        };
        Self {
            status,
            reason: MessageSystemReason::NoReason,
        }
    }

    fn project(context: &WorkCallContext, link: &LinkStatus, gate: CallAdmissionRefusal) -> Self {
        use CentralWorkRefusalStatus as Refusal;
        use MessageSystemStatus as Status;

        if gate == CallAdmissionRefusal::EnrollmentEnded {
            return Self {
                status: Refusal::EnrollmentEnded,
                reason: context.stored_ending.map_or(
                    MessageSystemReason::EnrollmentEndingPending,
                    MessageSystemReason::stored_ending,
                ),
            };
        }
        if matches!(
            gate,
            CallAdmissionRefusal::LinkMismatch | CallAdmissionRefusal::RunRetiring
        ) {
            return Self::from_gate(gate);
        }
        let observation =
            MessageSystemObservation::project(&context.supervisor, link, context.stored_ending);
        let status = match observation.status {
            Status::Starting => Refusal::Starting,
            Status::Connecting => Refusal::Connecting,
            Status::Registering => Refusal::Registering,
            Status::Restarting => Refusal::Restarting,
            Status::RegistrationFailed => Refusal::RegistrationFailed,
            Status::Fault => Refusal::Fault,
            Status::EnrollmentUnreadable => Refusal::EnrollmentUnreadable,
            Status::NotEnrolled => Refusal::NotEnrolled,
            Status::EnrollmentEnded => Refusal::EnrollmentEnded,
            Status::EnrollmentMismatch => Refusal::EnrollmentMismatch,
            Status::RunRetired => Refusal::RunRetired,
            Status::Stopping => Refusal::Stopping,
            Status::Stopped => Refusal::Stopped,
            Status::Connected => {
                return Self {
                    status: Refusal::Connecting,
                    reason: MessageSystemReason::NoReason,
                };
            }
        };
        Self {
            status,
            reason: observation.reason,
        }
    }
}

pub(crate) struct WorkCallContext {
    pub(crate) supervisor: State,
    pub(crate) lane: Option<CentralCallHandle>,
    pub(crate) stored_ending: Option<EnrollmentEnd>,
    pub(crate) ended_enrollment: Option<WorkLinkEnrollment>,
    pub(crate) enrollment_store: Option<MachineEnrollmentStore>,
}

/// Submits typed Mac work through the current registered link.
#[derive(Clone)]
pub struct CentralWorkPort {
    pub(crate) changes: MachineChangeNoticePort,
    inbox: Option<crate::MessageFront>,
    context: watch::Receiver<WorkCallContext>,
    link: watch::Receiver<LinkStatus>,
    #[cfg(any(feature = "call-lane-test-support", feature = "test-support"))]
    fixture_senders: Option<(watch::Sender<WorkCallContext>, watch::Sender<LinkStatus>)>,
}

/// A wake means the caller must resample registration, even when several edges coalesced.
enum RegistrationSource {
    System {
        context: watch::Receiver<WorkCallContext>,
        link: watch::Receiver<LinkStatus>,
    },
    Unit(CentralCallHandle),
}

pub struct RegisteredLinkWatcher {
    source: RegistrationSource,
    last_link: Option<RegisteredWorkLink>,
    lane_changes: Option<watch::Receiver<u64>>,
}

/// A single recovery walk may read multiple pages, always on the originating link.
pub struct CatchUpPermit(RegisteredWorkLink);

impl CatchUpPermit {
    #[must_use]
    pub fn link(&self) -> &RegisteredWorkLink {
        &self.0
    }

    pub(crate) fn for_control(
        central: &CentralCallHandle,
        call: &switchboard_central_link::link_lane::IncomingMacCall,
    ) -> Option<Self> {
        let central_link_protocol::MacCall::ControlSession(request) = call.request.as_ref() else {
            return None;
        };
        central
            .registered_work_link()
            .ok()
            .filter(|link| {
                let enrollment = link.enrollment();
                link.connection() == &call.connection.admitted().connection
                    && request.target.machine_id == enrollment.machine_id
                    && request.target.organization_id == enrollment.organization_id
                    && request.target.enrollment_id == enrollment.enrollment_id
            })
            .map(Self)
    }
}

pub struct SessionControlPushWake(watch::Receiver<Option<RegisteredWorkLink>>);

impl SessionControlPushWake {
    pub async fn changed(&mut self) -> Option<CatchUpPermit> {
        self.0.changed().await.ok()?;
        self.0.borrow_and_update().clone().map(CatchUpPermit)
    }
}

impl RegisteredLinkWatcher {
    /// A stopping message unit reports its own schedule outcomes until its lane retires.
    pub(crate) fn for_unit(lane: CentralCallHandle) -> Self {
        let lane_changes = Some(lane.subscribe_link_changes());
        let last_link = lane.registered_work_link().ok();
        Self {
            source: RegistrationSource::Unit(lane),
            lane_changes,
            last_link,
        }
    }

    fn current(&self) -> Option<RegisteredWorkLink> {
        match &self.source {
            RegistrationSource::Unit(lane) => lane.registered_work_link().ok(),
            RegistrationSource::System { context, .. } => {
                context.borrow().lane.as_ref()?.registered_work_link().ok()
            }
        }
    }

    /// Observe the initial registration and each distinct physical replacement once.
    pub async fn next_reconnect(&mut self) -> Option<CatchUpPermit> {
        loop {
            let current = self.current();
            if let Some(link) = current
                && self.last_link.as_ref() != Some(&link)
            {
                self.last_link = Some(link.clone());
                return Some(CatchUpPermit(link));
            }
            self.changed().await.ok()?;
        }
    }

    /// Relay link changes to consumers that only need an invalidation signal.
    pub async fn forward_reconnects(
        mut self,
        sender: watch::Sender<()>,
        stop: impl Future<Output = ()>,
    ) {
        tokio::pin!(stop);
        loop {
            tokio::select! {
                () = &mut stop => return,
                permit = self.next_reconnect() => {
                    if permit.is_none() || sender.send(()).is_err() { return; }
                }
            }
        }
    }

    pub(crate) fn skip_current(&mut self) {
        self.last_link = self.current();
    }

    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        let RegistrationSource::System { context, link } = &mut self.source else {
            return match &mut self.lane_changes {
                Some(changes) => changes.changed().await,
                None => std::future::pending().await,
            };
        };
        tokio::select! {
            biased;
            changed = async {
                match &mut self.lane_changes {
                    Some(lane) => lane.changed().await,
                    None => std::future::pending().await,
                }
            } => {
                // A retired lane can disappear before we observe its replacement.
                if changed.is_err() {
                    self.lane_changes = None;
                }
            }
            changed = context.changed() => {
                changed?;
                self.lane_changes = context.borrow_and_update().lane.as_ref()
                    .map(CentralCallHandle::subscribe_link_changes);
            }
            changed = link.changed() => {
                changed?;
                link.borrow_and_update();
            }
        }
        Ok(())
    }
}

impl CentralWorkPort {
    pub(crate) fn current_lane(&self) -> Option<CentralCallHandle> {
        self.context.borrow().lane.clone()
    }

    /// Slots belong to one unit. A new unit publishes its own registration event.
    #[must_use]
    pub fn owed_work_slot<K: Ord + Send + 'static>(
        &self,
    ) -> Option<switchboard_central_link::owed_work::OwedWorkSlot<K>> {
        self.context
            .borrow()
            .lane
            .as_ref()
            .map(CentralCallHandle::owed_work_slot)
    }

    pub(crate) fn with_inbox(mut self, inbox: crate::MessageFront) -> Self {
        self.inbox = Some(inbox);
        self
    }

    /// Stop pending notice attempts after the Mac mirrors Central's close.
    pub async fn stop_waiting_notices_for_closed_session(
        &self,
        target: &workspace_ids::SessionRef,
    ) -> Result<(), switchboard_message_custody::custody_link::CustodyLinkError> {
        use switchboard_message_custody::custody_link::CustodyLinkError;
        #[cfg(any(feature = "call-lane-test-support", feature = "test-support"))]
        if self.fixture_senders.is_some() {
            // A standalone call lane has no inbox or delivery worker.
            return Ok(());
        }
        let custody = self
            .inbox
            .as_ref()
            .ok_or(CustodyLinkError::TaskClosed)?
            .custody()
            .map_err(|_| CustodyLinkError::TaskClosed)?;
        custody
            .stop_waiting_notices_for_closed_session(target.clone())
            .await
    }

    /// Drive the real submission and reply checks with a fixture-owned call lane.
    #[cfg(any(feature = "call-lane-test-support", feature = "test-support"))]
    #[must_use]
    pub fn for_registered_test_lane(
        lane: CentralCallHandle,
        pair: crate::EnrollmentPair,
        machine_id: workspace_ids::MachineId,
    ) -> Self {
        let context = WorkCallContext {
            supervisor: State::Running {
                generation: crate::Generation(std::num::NonZeroU64::MIN),
                pair,
            },
            lane: Some(lane),
            stored_ending: None,
            ended_enrollment: None,
            enrollment_store: None,
        };
        let (context_tx, context) = watch::channel(context);
        let (link_tx, link) = watch::channel(LinkStatus::Connected { machine_id });
        let mut port = Self::new(context, link);
        port.fixture_senders = Some((context_tx, link_tx));
        port
    }

    /// Read the exact durable enrollment backing the active message unit.
    /// A socket may reconnect independently of its enrollment.
    pub async fn current_local_enrollment(&self) -> Option<WorkLinkEnrollment> {
        let (front, store) = {
            let context = self.context.borrow();
            (
                context.supervisor.front(),
                context.enrollment_store.clone()?,
            )
        };
        let EnrollmentMetadata::Active { key, .. } = store.read_metadata().await.ok()? else {
            return None;
        };
        let context = self.context.borrow();
        if context.supervisor.front() != front || context.stored_ending.is_some() {
            return None;
        }
        if matches!(
            *self.link.borrow(),
            LinkStatus::RunRetired | LinkStatus::EnrollmentEnded { .. }
        ) {
            return None;
        }
        Some(WorkLinkEnrollment {
            machine_id: key.machine_id,
            organization_id: key.organization_id.to_string().try_into().ok()?,
            enrollment_id: key.enrollment_id.to_string().try_into().ok()?,
        })
    }

    /// Enrollment identified by the owning enrollment store's terminal observation.
    #[must_use]
    pub fn ended_enrollment(&self) -> Option<WorkLinkEnrollment> {
        self.context.borrow().ended_enrollment.clone()
    }
    pub(crate) fn new(
        context: watch::Receiver<WorkCallContext>,
        link: watch::Receiver<LinkStatus>,
    ) -> Self {
        Self {
            changes: MachineChangeNoticePort::default(),
            inbox: None,
            context,
            link,
            #[cfg(any(feature = "call-lane-test-support", feature = "test-support"))]
            fixture_senders: None,
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.context.borrow().lane.is_some()
            && matches!(*self.link.borrow(), LinkStatus::Connected { .. })
    }

    /// Whether no authoritative observation forbids trusting the durable `Active`
    /// enrollment stored in `credentials.sqlite` (for cold startup before the WebSocket
    /// connects, or while temporarily offline).
    #[must_use]
    pub fn allows_durable_enrollment_fallback(&self) -> bool {
        let context = self.context.borrow();
        if context.stored_ending.is_some() {
            return false;
        }
        let observation = MessageSystemObservation::project(
            &context.supervisor,
            &self.link.borrow(),
            context.stored_ending,
        );
        matches!(
            observation.status,
            MessageSystemStatus::Starting
                | MessageSystemStatus::Connecting
                | MessageSystemStatus::Registering
                | MessageSystemStatus::Restarting
                | MessageSystemStatus::Connected
                | MessageSystemStatus::Fault
        )
    }

    #[must_use]
    pub fn session_control_changes(&self) -> SessionControlPushWake {
        SessionControlPushWake(self.changes.controls())
    }

    #[must_use]
    pub fn keep_warm_changes(&self) -> KeepWarmPushWake {
        self.changes.keep_warm()
    }

    pub async fn catch_up<Rpc: ReconnectCatchUpRpc>(
        &self,
        permit: &CatchUpPermit,
        target: Rpc::Target,
        request: Rpc::Request,
        budget: Duration,
    ) -> CentralWorkOutcome<Rpc::Reply> {
        self.submit(
            Rpc::recovery_request(target, request),
            Rpc::take_recovery_reply,
            CallLimit::Budget(budget),
            Some(permit.link()),
        )
        .await
    }

    pub async fn call_with_budget<Rpc: MacWorkRpc>(
        &self,
        target: Rpc::Target,
        request: Rpc::Request,
        budget: Duration,
    ) -> CentralWorkOutcome<Rpc::Reply> {
        self.submit(
            Rpc::work_request(target, request),
            Rpc::take_work_reply,
            CallLimit::Budget(budget),
            None,
        )
        .await
    }

    pub async fn call_on_with_budget<Rpc: MacWorkRpc>(
        &self,
        link: &RegisteredWorkLink,
        target: Rpc::Target,
        request: Rpc::Request,
        budget: Duration,
    ) -> CentralWorkOutcome<Rpc::Reply> {
        self.submit(
            Rpc::work_request(target, request),
            Rpc::take_work_reply,
            CallLimit::Budget(budget),
            Some(link),
        )
        .await
    }

    pub async fn call<Rpc: MacWorkRpc>(
        &self,
        target: Rpc::Target,
        request: Rpc::Request,
        deadline: ClockInstant,
    ) -> CentralWorkOutcome<Rpc::Reply> {
        self.submit(
            Rpc::work_request(target, request),
            Rpc::take_work_reply,
            CallLimit::Deadline(deadline),
            None,
        )
        .await
    }

    /// Samples the admission gate used by Central work, independently of
    /// the operator status publication.
    pub fn registered_link(&self) -> Result<RegisteredWorkLink, CentralWorkRefusal> {
        let context = self.context.borrow();
        let link = self.link.borrow();
        context
            .lane
            .as_ref()
            .ok_or(CallAdmissionRefusal::Unavailable)
            .and_then(CentralCallHandle::registered_work_link)
            .map_err(|gate| CentralWorkRefusal::project(&context, &link, gate))
    }

    pub fn request_retirement(&self, link: &RegisteredWorkLink) {
        if let Some(lane) = &self.context.borrow().lane {
            lane.request_retirement(link);
        }
    }

    #[must_use]
    pub fn subscribe_registered_link(&self) -> RegisteredLinkWatcher {
        let mut context = self.context.clone();
        let mut link = self.link.clone();
        let lane_changes = context
            .borrow_and_update()
            .lane
            .as_ref()
            .map(CentralCallHandle::subscribe_link_changes);
        link.borrow_and_update();
        RegisteredLinkWatcher {
            source: RegistrationSource::System { context, link },
            last_link: None,
            lane_changes,
        }
    }

    /// Wait for a new work attempt, or an authoritative loss of enrollment.
    pub async fn next_registered_link(
        &self,
        previous: Option<&RegisteredWorkLink>,
    ) -> Option<Result<RegisteredWorkLink, CentralWorkRefusal>> {
        let mut changes = self.subscribe_registered_link();
        loop {
            match self.registered_link() {
                Ok(link) if previous != Some(&link) => return Some(Ok(link)),
                Err(refusal)
                    if matches!(
                        refusal.status,
                        CentralWorkRefusalStatus::EnrollmentEnded
                            | CentralWorkRefusalStatus::EnrollmentMismatch
                            | CentralWorkRefusalStatus::Stopped
                    ) =>
                {
                    return Some(Err(refusal));
                }
                _ => {}
            }
            changes.changed().await.ok()?;
        }
    }

    pub async fn call_on<Rpc: MacWorkRpc>(
        &self,
        link: &RegisteredWorkLink,
        target: Rpc::Target,
        request: Rpc::Request,
        deadline: ClockInstant,
    ) -> CentralWorkOutcome<Rpc::Reply> {
        self.submit(
            Rpc::work_request(target, request),
            Rpc::take_work_reply,
            CallLimit::Deadline(deadline),
            Some(link),
        )
        .await
    }

    async fn submit<Reply>(
        &self,
        call: MacWorkCall,
        decode: fn(MacWorkReply) -> Option<Reply>,
        limit: CallLimit,
        expected_link: Option<&RegisteredWorkLink>,
    ) -> CentralWorkOutcome<Reply> {
        let receipt = {
            // These borrows pin the supervisor generation and its live link
            // observation across the synchronous admission decision.
            let context = self.context.borrow();
            let link = self.link.borrow();
            let deadline = match limit {
                CallLimit::Deadline(at) => at,
                CallLimit::Budget(duration) => context
                    .lane
                    .as_ref()
                    .and_then(|lane| lane.call_deadline(duration))
                    .unwrap_or(ClockInstant::ZERO),
            };
            let submission = match (&context.lane, expected_link) {
                (Some(lane), Some(expected)) => lane.submit_on(expected, call, deadline),
                (Some(lane), None) => lane.submit(call, deadline),
                (None, _) => {
                    CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable)
                }
            };
            match submission {
                CentralCallSubmission::Accepted(receipt) => receipt,
                CentralCallSubmission::NotReached(reason) => {
                    return CentralWorkOutcome::NotReached(reason);
                }
                CentralCallSubmission::RefusedByLink(gate) => {
                    return CentralWorkOutcome::RefusedByLink(CentralWorkRefusal::project(
                        &context, &link, gate,
                    ));
                }
            }
        };
        settled(receipt.resolve().await, decode)
    }
}

enum CallLimit {
    Deadline(ClockInstant),
    Budget(Duration),
}

/// One typed call on a link unit's own lane, for the work inside that unit. `CentralWorkPort`
/// refuses every call from the moment the unit begins to stop; this lane works until its link ends.
pub(crate) async fn call_on_own_lane<Rpc: MacWorkRpc>(
    lane: &CentralCallHandle,
    target: Rpc::Target,
    request: Rpc::Request,
    deadline: ClockInstant,
) -> CentralWorkOutcome<Rpc::Reply> {
    match lane.submit(Rpc::work_request(target, request), deadline) {
        CentralCallSubmission::Accepted(receipt) => {
            settled(receipt.resolve().await, Rpc::take_work_reply)
        }
        CentralCallSubmission::NotReached(reason) => CentralWorkOutcome::NotReached(reason),
        CentralCallSubmission::RefusedByLink(gate) => {
            CentralWorkOutcome::RefusedByLink(CentralWorkRefusal::from_gate(gate))
        }
    }
}

fn settled<Reply>(
    settlement: CallSettlement,
    decode: fn(MacWorkReply) -> Option<Reply>,
) -> CentralWorkOutcome<Reply> {
    match settlement {
        CallSettlement::Answered(reply) => match decode(*reply) {
            Some(reply) => CentralWorkOutcome::Answered(reply),
            None => {
                tracing::error!("verified Central work reply did not match its submitted RPC");
                CentralWorkOutcome::AnswerLost(CallEnding::InvalidFrame)
            }
        },
        CallSettlement::RefusedByCentral(reason) => CentralWorkOutcome::RefusedByCentral(reason),
        CallSettlement::NotReached(reason) => CentralWorkOutcome::NotReached(reason),
        CallSettlement::AnswerLost(cause) => CentralWorkOutcome::AnswerLost(cause),
    }
}

#[cfg(test)]
#[path = "central_work_port_test.rs"]
mod tests;
