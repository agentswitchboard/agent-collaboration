use std::{sync::Arc, time::Duration};

use central_link_client::{ClientAction, LinkClient};
use central_link_protocol::{
    LinkCallRefusal, MacWorkRpc, TypedCallResult,
    session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc},
};
use futures_util::FutureExt;
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;

use super::{
    CALL_CAPACITY, CallAdmissionRefusal, CallEnding, CallNotReached, CallSettlement,
    CentralCallHandle, CentralCallSubmission, LaneEntry, WireWriteFence, WorkLinkEnrollment,
};

#[test]
fn stale_register_cannot_queue_on_a_same_organization_replacement() {
    let (clock, enrollment) = lane_enrollment();
    let attempt = || connection_attempt(&clock, &enrollment);
    let mut replacement = enrollment.clone();
    replacement.enrollment_id = "019f0000-0000-7000-8000-000000000011"
        .to_owned()
        .try_into()
        .unwrap();
    let calls = CentralCallHandle::default();
    calls.attach_clock(clock.clone());
    let old_attempt = attempt();
    calls.registered(old_attempt.clone(), Some(enrollment.clone()));
    let launch_link = calls.registered_work_link().unwrap();
    assert_eq!(launch_link.enrollment(), &enrollment);

    // The start already sampled readiness when the socket was replaced.
    calls.retire(&old_attempt, CallEnding::SettingsChanged);
    let replacement_attempt = attempt();
    calls.registered(replacement_attempt.clone(), Some(replacement.clone()));
    let current_link = calls.registered_work_link().unwrap();
    assert_eq!(current_link.enrollment(), &replacement);

    let register = |mode| {
        RegisterFleetSessionRpc::work_request(
            replacement.organization_id.clone(),
            serde_json::from_value(json!({
                "agentSessionId": "provider-session-1",
                "workspaceId": "019f0000-0000-7000-8000-000000000020",
                "agentProgram": "claude",
                "sessionKind": {"kind": "ordinary"},
                "creator": {"kind": "routerOperator"},
                "mode": {"kind": mode},
            }))
            .unwrap(),
        )
    };
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(5));
    let fence = WireWriteFence::new(clock.clone());
    for mode in ["initial", "crashRecovery"] {
        assert!(matches!(
            calls.submit_on(&launch_link, register(mode), deadline),
            CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::LinkMismatch)
        ));
        assert!(
            calls
                .begin_write(&replacement_attempt, now, &fence)
                .is_none()
        );
    }
    let CentralCallSubmission::Accepted(current_receipt) =
        calls.submit_on(&current_link, register("initial"), deadline)
    else {
        panic!("the current enrollment must admit its own register");
    };
    assert_eq!(current_receipt.connection(), &replacement_attempt);
    assert!(
        calls
            .begin_write(&replacement_attempt, now, &fence)
            .is_some()
    );
}

#[tokio::test]
async fn old_reader_cannot_refuse_the_same_correlation_on_a_new_connection() {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let attempt = || {
        let machine = "019f0000-0000-7000-8000-000000000002".parse().unwrap();
        let mut client = LinkClient::new(machine, clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            panic!("a new client begins with a due attempt");
        };
        attempt
    };
    let calls = CentralCallHandle::default();
    calls.attach_clock(clock.clone());
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(5));
    let offer = || {
        let request = EndFleetSessionRpc::work_request(
            serde_json::from_value(json!("019f0000-0000-7000-8000-000000000001")).unwrap(),
            serde_json::from_value(json!({
                "target":{"kind":"centralId","sessionId":"019f0000-0000-7000-8000-000000000002","attachmentGeneration":1},
                "cause":{"kind":"givenUp"}
            }))
            .unwrap(),
        );
        let CentralCallSubmission::Accepted(receipt) = calls.submit(request, deadline) else {
            panic!("the registered call must be accepted");
        };
        receipt
    };
    let old = attempt();
    calls.registered(old.clone(), None);
    let fence = WireWriteFence::new(clock.clone());
    let old_receipt = offer();
    let correlation = old_receipt.key.correlation.clone();
    calls.begin_write(&old, now, &fence).unwrap().flushed();
    calls.retire(&old, CallEnding::CarrierClosed(None));

    let replacement = attempt();
    assert_ne!(old, replacement);
    calls.registered(replacement.clone(), None);
    let mut replacement_receipt = offer();
    {
        let mut guard = calls.0.lock();
        let Some(LaneEntry::Call(front)) = guard.entries.front_mut() else {
            panic!("expected Call entry at front");
        };
        front.key.correlation = correlation.clone();
    }
    replacement_receipt.key.correlation = correlation.clone();
    calls
        .begin_write(&replacement, now, &fence)
        .unwrap()
        .flushed();
    let result = replacement_receipt.resolve();
    tokio::pin!(result);
    let refuse = |reason| TypedCallResult::Refused { reason };
    calls.answer(
        &old,
        &correlation,
        refuse(LinkCallRefusal::WrongTarget),
        now,
    );
    assert!(result.as_mut().now_or_never().is_none());
    calls.answer(
        &replacement,
        &correlation,
        refuse(LinkCallRefusal::NotPermitted),
        now,
    );
    assert!(matches!(
        result.await,
        CallSettlement::RefusedByCentral(LinkCallRefusal::NotPermitted)
    ));
    assert!(matches!(
        old_receipt.resolve().await,
        CallSettlement::AnswerLost(CallEnding::CarrierClosed(None))
    ));
}

#[tokio::test]
async fn lane_full_reserves_place_and_grants_it_when_slot_settles_on_same_ready_link() {
    let (clock, enrollment) = lane_enrollment();
    let attempt = connection_attempt(&clock, &enrollment);
    let calls = CentralCallHandle::default();
    calls.attach_clock(clock.clone());
    calls.registered(attempt.clone(), Some(enrollment));
    let link = calls.registered_work_link().unwrap();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(5));

    let make_req = || {
        EndFleetSessionRpc::work_request(
            serde_json::from_value(json!("019f0000-0000-7000-8000-000000000001")).unwrap(),
            serde_json::from_value(json!({
                "target":{"kind":"centralId","sessionId":"019f0000-0000-7000-8000-000000000002","attachmentGeneration":1},
                "cause":{"kind":"givenUp"}
            }))
            .unwrap(),
        )
    };

    // Fill all 8 DEL-13 lane places on one continuously ready connection.
    let mut receipts = Vec::new();
    for _ in 0..CALL_CAPACITY {
        let CentralCallSubmission::Accepted(receipt) = calls.submit(make_req(), deadline) else {
            panic!("first 8 slots must be accepted");
        };
        receipts.push(receipt);
    }

    // Approval non-queuing probe hits LaneFull without disturbing the connection, and
    // reserve_place joins the FIFO line until a place opens on the same link.
    assert!(matches!(
        calls.submit_if_place_free(&link, make_req(), deadline),
        CentralCallSubmission::NotReached(CallNotReached::LaneFull)
    ));
    let reservation = calls.reserve_place(&link).unwrap();

    // Settling one slot grants the reserved place immediately on the SAME link.
    drop(receipts.remove(0));
    let place = reservation
        .wait()
        .await
        .expect("reserved place must arrive when a slot frees");
    assert!(matches!(
        calls.submit_with_place(place, &link, make_req(), deadline),
        CentralCallSubmission::Accepted(_)
    ));
}

fn lane_enrollment() -> (Arc<ManualClock>, WorkLinkEnrollment) {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let machine_id: workspace_ids::MachineId =
        "019f0000-0000-7000-8000-000000000002".parse().unwrap();
    let enrollment = WorkLinkEnrollment {
        machine_id,
        organization_id: "019f0000-0000-7000-8000-000000000001"
            .to_owned()
            .try_into()
            .unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-000000000010"
            .to_owned()
            .try_into()
            .unwrap(),
    };

    (clock, enrollment)
}

fn connection_attempt(
    clock: &Arc<ManualClock>,
    enrollment: &WorkLinkEnrollment,
) -> central_link_client::ConnectionAttempt {
    let mut client = LinkClient::new(enrollment.machine_id.clone(), clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("a new client begins with a due attempt");
    };
    attempt
}

#[test]
fn link_changes_track_admission_and_ignore_no_ops() {
    let (clock, enrollment) = lane_enrollment();
    let attempt = || connection_attempt(&clock, &enrollment);
    let calls = CentralCallHandle::default();
    let mut changes = calls.subscribe_link_changes();
    let first = attempt();
    calls.new_binding();
    assert!(!changes.has_changed().unwrap());

    calls.registered(first.clone(), Some(enrollment.clone()));
    assert_eq!(*changes.borrow_and_update(), 1);
    let link = calls.registered_work_link().unwrap();
    calls.registered(attempt(), Some(enrollment.clone()));
    calls.retire(&attempt(), CallEnding::SettingsChanged);
    assert!(!changes.has_changed().unwrap());

    calls.request_retirement(&link);
    assert_eq!(*changes.borrow_and_update(), 2);
    assert_eq!(
        calls.registered_work_link(),
        Err(CallAdmissionRefusal::RunRetiring)
    );
    calls.request_retirement(&link);
    calls.retire(&first, CallEnding::SettingsChanged);
    assert!(!changes.has_changed().unwrap());

    let second = attempt();
    calls.registered(second.clone(), Some(enrollment));
    assert_eq!(*changes.borrow_and_update(), 3);
    calls.request_retirement(&link);
    assert!(!changes.has_changed().unwrap());
    calls.retire(&second, CallEnding::SettingsChanged);
    assert_eq!(*changes.borrow_and_update(), 4);

    calls.enrollment_ended();
    assert_eq!(*changes.borrow_and_update(), 5);
    assert_eq!(
        calls.registered_work_link(),
        Err(CallAdmissionRefusal::EnrollmentEnded)
    );
    calls.enrollment_ended();
    assert!(!changes.has_changed().unwrap());
    calls.new_binding();
    assert_eq!(*changes.borrow_and_update(), 6);
    assert_eq!(
        calls.registered_work_link(),
        Err(CallAdmissionRefusal::Unavailable)
    );
}

#[path = "central_call_lane_queue_test.rs"]
mod queue_tests;

#[path = "central_call_lane_property_test.rs"]
mod property_tests;
