#![forbid(unsafe_code)]

use super::*;
use crate::{
    flush_clock::MachineFlushJitter,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
    session_proof::{
        LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
    },
};
use central_link_client::{
    ClientAction, CorrelatedRequestReply, CorrelatedStatusReply, LinkClient, LinkLaneEvent,
    PendingRunRegistration, RunRegistrationDecision, SubmitReceiptsCommand, WelcomeClockAnchor,
    WriteBatchCommand, WriteBatchDisposition,
};
use central_link_protocol::{DataFrame, FrameDirection, LinkFrame, RequestScope, decode_text};
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};
use switchboard_machine_core_store::{InboxStore, MachineLocalOutbox, MachineLocalStore};
use tokio::sync::watch;
use workspace_ids::{MachineId, SessionId};

#[tokio::test]
async fn stalled_immediate_proof_refuses_at_25_seconds() {
    let (_root, mut custody, clock, caller) = fixture().await;
    let query = message_query("019f0000-0000-7000-8000-000000000099".parse().unwrap()).unwrap();

    let result = at_deadline(&clock, custody.submit(caller, query));

    assert!(matches!(
        result,
        Submission::Refused(SubmitRefusal::CentralUnavailable)
    ));
}

#[tokio::test]
async fn stalled_status_preparation_is_unavailable_at_25_seconds() {
    let (_root, mut custody, clock, caller) = fixture().await;
    let query = RequestStatusQuery {
        request_id: "019f0000-0000-7000-8000-000000000098".parse().unwrap(),
        scope: RequestScope::Organization,
    };

    let result = at_deadline(&clock, custody.request_status(caller, query));

    assert_eq!(result, CustodyRequestStatus::StatusUnavailable);
}

fn at_deadline<T>(clock: &ManualClock, operation: impl Future<Output = T>) -> T {
    let mut operation = std::pin::pin!(operation);
    let mut context = Context::from_waker(Waker::noop());
    clock.advance(Duration::from_secs(7)).unwrap();
    assert!(operation.as_mut().poll(&mut context).is_pending());
    clock
        .advance(Duration::from_secs(25) - Duration::from_nanos(1))
        .unwrap();
    assert!(operation.as_mut().poll(&mut context).is_pending());
    clock.advance(Duration::from_nanos(1)).unwrap();
    let Poll::Ready(result) = operation.as_mut().poll(&mut context) else {
        panic!("custody must settle exactly 25 seconds after admission");
    };
    result
}

struct StalledProof;

impl RequestSessionProofProvider for StalledProof {
    fn current_local_binding<'a>(&'a self, _: &'a SessionRef) -> LocalSessionBindingFuture<'a> {
        Box::pin(pending())
    }

    fn current_proof<'a>(&'a self, _: &'a SessionRef) -> RequestSessionProofFuture<'a> {
        Box::pin(pending())
    }
}

async fn fixture() -> (tempfile::TempDir, CustodyLink, Arc<ManualClock>, Caller) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine.sqlite");
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let caller = Caller::Session(SessionRef {
        machine_id: machine.clone(),
        session_id: "sender".parse().unwrap(),
    });
    let mut client = LinkClient::new(machine.clone(), clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("expected an initial connection attempt");
    };
    let lane = Arc::new(RegisteredLane(registered_fixture(&AdmittedConnection {
        connection: attempt,
        clock_anchor: WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: clock.monotonic_now(),
        },
    })));
    let outbox = MachineLocalOutbox::new(MachineLocalStore::open(&path).await.unwrap());
    let work =
        OutboxWork::new(Box::new(outbox), clock.clone()).with_session_proof(Arc::new(StalledProof));
    let jitter = Arc::new(MachineFlushJitter::new(&machine));
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine,
        Arc::new(UnusedDirectory),
        clock.clone(),
    );
    let custody = CustodyLink::new(lane, clock.clone(), jitter, work, inbox);
    (root, custody, clock, caller)
}

struct UnusedDirectory;

impl RecipientSessionDirectory for UnusedDirectory {
    fn query_recipient_session<'a>(
        &'a self,
        _: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'a>> {
        panic!("no delivery expected")
    }
}

struct RegisteredLane(RegisteredConnection);
type LaneReply<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl ReadyLinkLane for RegisteredLane {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        watch::channel(Some(self.0.admitted().clone())).1
    }

    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        watch::channel(Some(self.0.clone())).1
    }

    fn submit_write_batch(&self, _: WriteBatchCommand) -> LaneReply<'_, WriteBatchDisposition> {
        panic!("no outbox batch expected")
    }

    fn submit_receipts(
        &self,
        _: SubmitReceiptsCommand,
    ) -> LaneReply<'_, LinkLaneDisposition<CorrelatedReceiptResults>> {
        panic!("no receipts expected")
    }

    fn request_status(
        &self,
        _: RequestStatusCommand,
    ) -> LaneReply<'_, LinkLaneDisposition<CorrelatedStatusReply>> {
        panic!("a stalled binding must not reach the link")
    }

    fn submit_immediate_request(
        &self,
        _: ImmediateRequestCommand,
    ) -> LaneReply<'_, LinkLaneDisposition<CorrelatedRequestReply>> {
        panic!("a stalled proof must not reach the link")
    }

    fn next_event(&self) -> LaneReply<'_, Option<LinkLaneEvent>> {
        panic!("no events expected")
    }
}

fn registered_fixture(admitted: &AdmittedConnection) -> RegisteredConnection {
    let request = r#"{"kind":"callCentral","correlationId":"019f0000-0000-7000-8000-000000000001","request":{"call":"registerRun","envelope":{"target":{"organizationId":"019f0000-0000-7000-8000-000000000002"},"body":{"routerRun":"019f0000-0000-7000-8000-000000000003"}}}}"#;
    let reply = r#"{"kind":"centralCallReply","correlationId":"019f0000-0000-7000-8000-000000000001","result":{"kind":"answered","reply":{"call":"registerRun","envelope":{"target":{"organizationId":"019f0000-0000-7000-8000-000000000002"},"body":{"kind":"registered"}}}}}"#;
    let request = decode_text(request, FrameDirection::ToCentral).unwrap();
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(reply, FrameDirection::ToRouter).unwrap()
    else {
        panic!("scripted peer must send a registration reply");
    };
    let mut pending = PendingRunRegistration::from_sent_frame(
        admitted.clone(),
        &request,
        ClockInstant::ZERO.after(Duration::from_secs(1)),
    )
    .unwrap();
    let RunRegistrationDecision::Registered(evidence) = pending.observe_reply(
        &admitted.connection,
        &correlation_id,
        &result,
        ClockInstant::ZERO,
    ) else {
        panic!("scripted peer must acknowledge the matching run");
    };
    RegisteredConnection::from_registration(evidence)
}
#[tokio::test]
async fn untouched_command_causes_reach_the_immediate_caller() {
    use central_link_client::{LinkLaneDisposition, UntouchedCommand as Cause};
    let (_root, _custody, clock, caller) = fixture().await;
    let query = message_query("019f0000-0000-7000-8000-000000000099".parse().unwrap()).unwrap();
    let SubmissionRoute::Immediate(payload) = choose_submission_route(query).unwrap() else {
        panic!("expected immediate query")
    };
    let request =
        prepare_immediate_request(caller, payload, clock.utc_now().timestamp_millis()).unwrap();
    for (cause, expected) in [
        (Cause::FrameTooLarge, SubmitRefusal::TooLargeToSend),
        (Cause::InvalidFrame, SubmitRefusal::InvalidFrame),
        (Cause::WriterBusy, SubmitRefusal::LinkBusy),
        (Cause::SendWindowElapsed, SubmitRefusal::SendWindowElapsed),
        (Cause::RunNotRegistered, SubmitRefusal::RunNotRegistered),
        (Cause::SinkRejected, SubmitRefusal::CentralUnavailable),
        (
            Cause::ConnectionUnavailable,
            SubmitRefusal::CentralUnavailable,
        ),
    ] {
        let Submission::Refused(actual) =
            settle_immediate_request(&request, LinkLaneDisposition::NotReached { cause })
        else {
            panic!("expected refusal")
        };
        assert_eq!(
            std::mem::discriminant(&actual),
            std::mem::discriminant(&expected),
            "{cause:?}"
        );
    }
}
