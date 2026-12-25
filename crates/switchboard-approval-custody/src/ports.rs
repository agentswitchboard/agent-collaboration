//! Leaf ports injected into Mac approval custody.

use std::sync::{Arc, Mutex, PoisonError};

use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, InvalidApprovalEnding, Raise, RegisterRunRequest,
    RequestContentsDigest, StopReceiptEnding, StopRequest,
};
use router_clock::RuntimeClock;
use switchboard_approval_holder::waiting_request::{LinkAttemptDisposition, WriterOutcome};
use switchboard_approval_ports::{WaitReleaseKind, WaitingRequestId};
use switchboard_run_gate::{CallKey, LinkAttempt, RunAuthority, RunGateEvent};
use uuid::{ContextV7, Timestamp, Uuid};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

/// Mints fresh UUIDv7 approval request IDs for one custody service.
pub trait ApprovalIdMint: Send + Sync {
    fn mint_request_id(&self) -> ApprovalRequestId;
}

/// Production UUIDv7 request-ID mint backed by the single injected runtime clock.
pub struct ClockApprovalIdMint {
    clock: Arc<dyn RuntimeClock>,
    context: Mutex<ContextV7>,
}

impl ClockApprovalIdMint {
    #[must_use]
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            clock,
            context: Mutex::new(ContextV7::new()),
        }
    }
}

impl ApprovalIdMint for ClockApprovalIdMint {
    fn mint_request_id(&self) -> ApprovalRequestId {
        let now = self.clock.utc_now();
        let secs = u64::try_from(now.timestamp()).unwrap_or(0);
        let nanos = now.timestamp_subsec_nanos();
        let context = self.context.lock().unwrap_or_else(PoisonError::into_inner);
        let ts = Timestamp::from_unix(&*context, secs, nanos);
        let raw = Uuid::new_v7(ts).hyphenated().to_string();
        ApprovalRequestId::try_from(raw).unwrap_or_else(|_| {
            // Timestamp::from_unix + Uuid::new_v7 always produces a canonical lowercase UUIDv7.
            let fallback = Uuid::new_v7(Timestamp::from_unix(&*context, 0, 0))
                .hyphenated()
                .to_string();
            ApprovalRequestId::try_from(fallback).unwrap_or_else(|_| unreachable_uuid_v7())
        })
    }
}

#[cold]
#[expect(
    clippy::expect_used,
    reason = "constant fallback is a validated lowercase RFC UUIDv7 literal"
)]
fn unreachable_uuid_v7() -> ApprovalRequestId {
    ApprovalRequestId::try_from("01900000-0000-7000-8000-000000000000".to_owned())
        .expect("static UUIDv7 literal is valid")
}

/// Synchronous Mac-local read of a managed session's Central session ID (zero network I/O).
pub trait ApprovalSessionRecordPort: Send + Sync {
    type ManagedAssociation: Clone + Send + Sync + 'static;

    fn central_session_id(
        &self,
        association: &Self::ManagedAssociation,
    ) -> Option<CentralSessionId>;
}

/// Synchronous outcome returned by the link when custody hands it an outgoing Raise or Stop call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkDispatch {
    /// The link accepted the call for asynchronous settlement through `on_attempt_settled`.
    InFlight,
    /// The link settled the call synchronously before returning.
    Immediate(LinkAttemptDisposition),
    /// The link's outbound call lane is temporarily full; the call was not accepted and
    /// remains eligible on the same ready link once a lane slot frees up.
    CapacityFull,
}

/// Outbound link boundary used by custody to dispatch typed Raise/Stop calls and retirements.
pub trait ApprovalLinkPort: Send + Sync {
    type Enrollment: Clone + Eq + Send + Sync + std::fmt::Debug + 'static;
    type Connection: Clone + Eq + Send + Sync + std::fmt::Debug + 'static;

    fn retry_now(&self) -> router_clock::ClockInstant;

    fn retry_schedule_changed(&self) {}

    fn register_run(
        &self,
        _authority: RunAuthority<Self::Enrollment>,
        _call: CallKey<Self::Connection>,
        _request: RegisterRunRequest,
    ) {
    }

    fn send_raise(
        &self,
        waiting_request: WaitingRequestId,
        authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: Raise,
    ) -> LinkDispatch;

    fn send_stop(
        &self,
        waiting_request: WaitingRequestId,
        authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: StopRequest,
    ) -> LinkDispatch;

    fn retire_connection(&self, link: LinkAttempt<Self::Connection>);
}

/// Recorded conflict when Central delivers an ending that disagrees with a frozen request or claim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedEndingConflict {
    pub request_id: ApprovalRequestId,
    pub reason: InvalidApprovalEnding,
}

/// Optional observer for diagnostics and deterministic tests.
pub trait CustodyObserver: Send + Sync {
    fn on_ending_conflict(&self, _conflict: RecordedEndingConflict) {}
    fn on_writer_resolved(&self, _waiting_request: &WaitingRequestId, _outcome: WriterOutcome) {}
    fn on_stop_reconciled(&self, _waiting_request: &WaitingRequestId, _ending: StopReceiptEnding) {}
    fn on_stop_not_visible(
        &self,
        _request_id: &ApprovalRequestId,
        _contents_digest: &RequestContentsDigest,
    ) {
    }
    fn on_unstarted_release(&self, _waiting_request: &WaitingRequestId, _kind: WaitReleaseKind) {}
    /// Hook invoked between planning an outbound wire call and the locked gate re-check before send.
    fn before_wire_dispatch(&self) {}
}

/// Default observer that records nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopCustodyObserver;

impl CustodyObserver for NoopCustodyObserver {}

/// Dyn-compatible link-facing callback surface implemented by `ApprovalCustodyService`.
pub trait ApprovalCustodyLinkCallbacks<Enrollment, Connection>: Send + Sync {
    /// Installs or switches the active run authority, fencing any waits of a prior run first.
    fn begin_run_authority_callback(&self, authority: RunAuthority<Enrollment>);

    fn handle_deliver_ending_boxed(
        &self,
        authority: RunAuthority<Enrollment>,
        link: LinkAttempt<Connection>,
        request: DeliverEndingRequest,
        on_reply: Box<dyn FnOnce(DeliverEndingReply) + Send>,
    ) -> Option<DeliverEndingReply>;

    fn on_attempt_settled_callback(
        &self,
        waiting_request: &WaitingRequestId,
        call: CallKey<Connection>,
        disposition: LinkAttemptDisposition,
    );

    fn on_run_gate_event_callback(&self, event: RunGateEvent<Enrollment, Connection>) -> bool;

    fn pump_due_calls_callback(&self);

    fn next_retry_deadline(&self) -> Option<router_clock::ClockInstant> {
        None
    }

    fn accepted_renewal(&self, _connection: &Connection) {}

    fn on_invalid_call(&self, waiting_request: &WaitingRequestId, call: CallKey<Connection>) {
        self.on_attempt_settled_callback(waiting_request, call, LinkAttemptDisposition::AnswerLost);
    }
}
