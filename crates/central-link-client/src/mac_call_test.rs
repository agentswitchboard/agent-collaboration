use std::sync::Arc;

use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, MacCall,
    MacCallReply, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalNoticeReply, ApprovalNoticeTarget, ApprovalServiceTarget,
        DeliverEndingReply, DeliverEndingRequest, RegisterRunReply,
    },
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::json;
use workspace_ids::{MachineId, RouterRunId};

use crate::{
    AdmittedConnection, ClientAction, IncomingMacCall, LinkClient, MacCallAnswerError,
    MacCallOutcome, PendingRunRegistration, RegisteredConnection, RunRegistrationDecision,
    WelcomeClockAnchor,
};

fn registered_connection() -> (RegisteredConnection, MachineId, RouterRunId) {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let machine: MachineId = "01934a50-1000-7000-8000-000000000002".parse().unwrap();
    let run: RouterRunId = "01934a50-1000-7000-8000-000000000004".parse().unwrap();
    let mut client = LinkClient::new(machine.clone(), clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("new client must start with a connect attempt");
    };
    let admitted = AdmittedConnection {
        connection: attempt.clone(),
        clock_anchor: WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: ClockInstant::ZERO,
        },
    };
    let org: ApprovalServiceTarget =
        serde_json::from_value(json!({"organizationId": "01934a50-1000-7000-8000-000000000001"}))
            .unwrap();
    let correlation: CorrelationId = "01934a50-1000-7000-8000-000000000009".parse().unwrap();
    let request_body = serde_json::from_value(json!({"routerRun": run.as_str()})).unwrap();
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(CentralCall::register_run(org.clone(), request_body)),
    });
    let mut pending = PendingRunRegistration::from_sent_frame(
        admitted,
        &frame,
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(5)),
    )
    .unwrap();
    let reply_body = RegisterRunReply::Registered {};
    let reply: CentralCallReply = serde_json::from_value(json!({
        "call": "registerRun",
        "envelope": {
            "target": org,
            "body": reply_body
        }
    }))
    .unwrap();
    let RunRegistrationDecision::Registered(evidence) = pending.observe_reply(
        &attempt,
        &correlation,
        &TypedCallResult::Answered { reply },
        clock.monotonic_now(),
    ) else {
        panic!("matching registerRun reply must produce registration evidence");
    };
    (
        RegisteredConnection::from_registration(evidence),
        machine,
        run,
    )
}

fn ending_target(machine: MachineId, run: RouterRunId) -> ApprovalHolderTarget {
    serde_json::from_value(json!({
        "organizationId": "01934a50-1000-7000-8000-000000000001",
        "machineId": machine,
        "enrollmentId": "01934a50-1000-7000-8000-000000000003",
        "routerRun": run
    }))
    .unwrap()
}

fn ending_call(target: ApprovalHolderTarget) -> Box<MacCall> {
    let body: DeliverEndingRequest = serde_json::from_value(json!({
        "requestId": "01934a50-1000-7000-8000-000000000010",
        "contentsDigest": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ending": {"kind": "providerApproval", "ending": {"kind": "timedOut"}}
    }))
    .unwrap();
    Box::new(
        serde_json::from_value(json!({
            "call": "deliverEnding",
            "envelope": { "target": target, "body": body }
        }))
        .unwrap(),
    )
}

#[test]
fn matching_answer_and_refusal_reach_the_receiver() {
    let (connection, machine, run) = registered_connection();
    let target = ending_target(machine, run);
    let (incoming, mut receiver) =
        IncomingMacCall::pair(connection.clone(), ending_call(target.clone()));
    assert!(incoming.answer.is_connection_open());
    assert_eq!(receiver.try_recv(), None);

    let reply = MacCallReply::deliver_ending(target.clone(), DeliverEndingReply::Received {});
    incoming.answer.answer(reply.clone()).unwrap();
    assert_eq!(
        receiver.try_recv(),
        Some(MacCallOutcome::Answered(Box::new(reply)))
    );

    let (incoming, mut receiver) = IncomingMacCall::pair(connection, ending_call(target));
    incoming
        .answer
        .refuse(LinkCallRefusal::WrongTarget)
        .unwrap();
    assert_eq!(
        receiver.try_recv(),
        Some(MacCallOutcome::Refused(LinkCallRefusal::WrongTarget))
    );
}

#[test]
fn mismatched_reply_kind_or_target_returns_error_and_counts_as_dropped() {
    let (connection, machine, run) = registered_connection();
    let target = ending_target(machine, run);

    // Wrong call kind
    let (incoming, mut receiver) =
        IncomingMacCall::pair(connection.clone(), ending_call(target.clone()));
    let wrong_kind = MacCallReply::approval_notice(
        ApprovalNoticeTarget {
            organization_id: target.organization_id.clone(),
            machine_id: target.machine_id.clone(),
            enrollment_id: target.enrollment_id.clone(),
            session_id: "01934a50-1000-7000-8000-000000000011".parse().unwrap(),
        },
        ApprovalNoticeReply::Received {},
    );
    assert_eq!(
        incoming.answer.answer(wrong_kind),
        Err(MacCallAnswerError::ReplyMismatch)
    );
    assert_eq!(receiver.try_recv(), Some(MacCallOutcome::Dropped));

    // Wrong target run
    let (incoming, mut receiver) = IncomingMacCall::pair(connection, ending_call(target.clone()));
    let mut wrong_target = target;
    wrong_target.router_run = "01934a50-1000-7000-8000-000000000099".parse().unwrap();
    let wrong_reply = MacCallReply::deliver_ending(wrong_target, DeliverEndingReply::Received {});
    assert_eq!(
        incoming.answer.answer(wrong_reply),
        Err(MacCallAnswerError::ReplyMismatch)
    );
    assert_eq!(receiver.try_recv(), Some(MacCallOutcome::Dropped));
}

#[test]
fn dropping_the_answer_or_closing_the_connection_is_observed_deterministically() {
    let (connection, machine, run) = registered_connection();
    let target = ending_target(machine, run);

    let (incoming, mut receiver) =
        IncomingMacCall::pair(connection.clone(), ending_call(target.clone()));
    drop(incoming.answer);
    assert_eq!(receiver.try_recv(), Some(MacCallOutcome::Dropped));

    let (incoming, receiver) = IncomingMacCall::pair(connection, ending_call(target.clone()));
    drop(receiver);
    assert!(!incoming.answer.is_connection_open());
    let reply = MacCallReply::deliver_ending(target, DeliverEndingReply::Received {});
    assert_eq!(
        incoming.answer.answer(reply),
        Err(MacCallAnswerError::ConnectionClosed)
    );
}

#[tokio::test]
async fn closed_future_resolves_when_the_table_receiver_drops() {
    let (connection, machine, run) = registered_connection();
    let target = ending_target(machine, run);
    let (mut incoming, receiver) = IncomingMacCall::pair(connection, ending_call(target));
    assert!(incoming.answer.is_connection_open());
    drop(receiver);
    incoming.answer.closed().await;
    assert!(!incoming.answer.is_connection_open());
}
