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
    CallAdmissionRefusal, CallEnding, CallSettlement, CentralCallHandle, CentralCallSubmission,
    WireWriteFence, WorkLinkEnrollment,
};

#[test]
fn stale_register_cannot_queue_on_a_same_organization_replacement() {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let machine_id: workspace_ids::MachineId =
        "019f0000-0000-7000-8000-000000000002".parse().unwrap();
    let attempt = || {
        let mut client = LinkClient::new(machine_id.clone(), clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            panic!("a new client begins with a due attempt");
        };
        attempt
    };
    let enrollment = WorkLinkEnrollment {
        machine_id: machine_id.clone(),
        organization_id: "019f0000-0000-7000-8000-000000000001"
            .to_owned()
            .try_into()
            .unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-000000000010"
            .to_owned()
            .try_into()
            .unwrap(),
    };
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
            CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable)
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
                "target":{"kind":"centralId","sessionId":"019f0000-0000-7000-8000-000000000002"},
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
    calls.0.lock().entries.front_mut().unwrap().key.correlation = correlation.clone();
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
