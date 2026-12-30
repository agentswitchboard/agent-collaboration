use super::super::LiveApprovalConnection;
use super::{ApprovalLinkBridge, Expiry, report_expiry};
use central_link_protocol::{
    CentralCall, CentralCallReply, approval_rpc::ExpireApprovalLeaseReply,
};
use futures_util::FutureExt;
use router_clock::ManualClock;
use std::{sync::Arc, time::Duration};
use switchboard_central_link::{
    central_call_lane::CentralCallHandle, lease_source::WorkLinkEnrollment,
};

fn pending_expiry() -> Expiry {
    (
        "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
        "019f0000-0000-7000-8000-000000000012".parse().unwrap(),
    )
}

fn register(
    bridge: &ApprovalLinkBridge,
    calls: &CentralCallHandle,
    run: workspace_ids::RouterRunId,
) {
    calls
        .open_fresh_link_for_test(
            bridge.clock.clone(),
            WorkLinkEnrollment {
                machine_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
                organization_id: "019f0000-0000-7000-8000-000000000001"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                enrollment_id: "019f0000-0000-7000-8000-000000000010"
                    .to_owned()
                    .try_into()
                    .unwrap(),
            },
        )
        .unwrap();
    bridge.lock().current = Some(LiveApprovalConnection {
        conn_id: 1,
        work_link: calls.registered_work_link().unwrap(),
        router_run: run,
        central_calls: calls.clone(),
    });
}

#[test]
fn expiry_survives_disconnects_and_lost_answers_until_the_same_run_gets_a_reply() {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let bridge = ApprovalLinkBridge::new(clock.clone());
    let key = pending_expiry();
    let mut report = std::pin::pin!(report_expiry(bridge.clone(), key.clone()));

    // No registration through the first four attempts.
    assert!(report.as_mut().now_or_never().is_none());
    for delay in [5, 10, 20] {
        clock.advance(Duration::from_secs(delay)).unwrap();
        assert!(report.as_mut().now_or_never().is_none());
    }

    let calls = CentralCallHandle::default();
    register(&bridge, &calls, key.1.clone());
    let link = calls.registered_work_link().unwrap();
    for delay in [40, 60, 60, 60] {
        clock.advance(Duration::from_secs(delay - 1)).unwrap();
        assert!(report.as_mut().now_or_never().is_none());
        assert!(
            calls
                .refuse_central_fault_for_test(link.connection(), clock.clone())
                .is_none()
        );
        clock.advance(Duration::from_secs(1)).unwrap();
        assert!(report.as_mut().now_or_never().is_none());
        let sent = calls.leave_unanswered_for_test(link.connection(), clock.clone(), || {
            clock.advance(super::APPROVAL_CALL_BUDGET).unwrap();
        });
        assert!(
            matches!(sent, Some(CentralCall::ExpireApprovalLease(envelope))
            if envelope.body.approval_grant_lease_id == key.0 && envelope.body.router_run == key.1)
        );
        assert!(report.as_mut().now_or_never().is_none());
    }

    clock.advance(Duration::from_secs(60)).unwrap();
    assert!(report.as_mut().now_or_never().is_none());
    calls
        .take_and_answer_next_for_test(link.connection(), clock, |request| {
            let CentralCall::ExpireApprovalLease(envelope) = request else {
                panic!("expected a fenced expiry")
            };
            assert_eq!(envelope.body.approval_grant_lease_id, key.0);
            assert_eq!(envelope.body.router_run, key.1);
            CentralCallReply::ExpireApprovalLease(
                serde_json::from_value(serde_json::json!({
                    "target": envelope.target, "body": ExpireApprovalLeaseReply::Expired {}
                }))
                .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(report.as_mut().now_or_never(), Some(Some(key)));
}

#[test]
fn a_new_run_retires_the_retry_without_sending_the_old_expiry() {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let bridge = ApprovalLinkBridge::new(clock.clone());
    let key = pending_expiry();
    let mut report = std::pin::pin!(report_expiry(bridge.clone(), key.clone()));
    assert!(report.as_mut().now_or_never().is_none());

    let calls = CentralCallHandle::default();
    register(
        &bridge,
        &calls,
        "019f0000-0000-7000-8000-000000000013".parse().unwrap(),
    );
    let link = calls.registered_work_link().unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();
    assert_eq!(report.as_mut().now_or_never(), Some(Some(key)));
    assert!(
        calls
            .refuse_central_fault_for_test(link.connection(), clock)
            .is_none()
    );
}

#[test]
fn lost_ack_retries_on_the_same_link_and_stops_after_the_armed_answer() {
    use central_link_protocol::approval_rpc::ActivateApprovalLeaseAckReply;
    use futures_util::StreamExt;
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let bridge = ApprovalLinkBridge::new(clock.clone());
    let key = pending_expiry();
    let calls = CentralCallHandle::default();
    register(&bridge, &calls, key.1.clone());
    let link = calls.registered_work_link().unwrap();
    let mut leases = super::LeaseLink::default();
    leases.acknowledge(&bridge, key.clone());
    for delay in [5, 10, 20, 40, 60, 60] {
        assert!(leases.pending.next().now_or_never().is_none());
        let sent = calls.leave_unanswered_for_test(link.connection(), clock.clone(), || {
            clock.advance(super::APPROVAL_CALL_BUDGET).unwrap();
        });
        assert!(
            matches!(sent, Some(CentralCall::ActivateApprovalLeaseAck(envelope))
            if envelope.body.approval_grant_lease_id == key.0 && envelope.body.router_run == key.1)
        );
        assert!(leases.pending.next().now_or_never().is_none());
        leases.acknowledge(&bridge, key.clone());
        clock.advance(Duration::from_secs(delay - 1)).unwrap();
        assert!(leases.pending.next().now_or_never().is_none());
        assert!(
            calls
                .refuse_central_fault_for_test(link.connection(), clock.clone())
                .is_none()
        );
        clock.advance(Duration::from_secs(1)).unwrap();
    }
    assert!(leases.pending.next().now_or_never().is_none());
    calls
        .take_and_answer_next_for_test(link.connection(), clock, |call| {
            let CentralCall::ActivateApprovalLeaseAck(envelope) = call else {
                panic!("expected arm acknowledgement")
            };
            CentralCallReply::ActivateApprovalLeaseAck(
                serde_json::from_value(serde_json::json!({
                    "target":envelope.target, "body":ActivateApprovalLeaseAckReply::Armed {}
                }))
                .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(leases.pending.next().now_or_never(), Some(Some(None)));
    assert!(leases.pending.is_empty());
}
