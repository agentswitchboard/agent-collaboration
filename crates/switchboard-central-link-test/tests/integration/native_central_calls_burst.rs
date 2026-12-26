//! Real-link concurrency proof for T-0166: 13 and 40 concurrent work calls against a joined
//! Tokio Central all get answered while never exceeding 8 calls on the wire at once.
//! Uses only existing public APIs so it can run red on unchanged `main` (`9382f8c61`).

use std::{
    future::{Future, poll_fn},
    sync::Arc,
    task::Poll,
    time::Duration,
};

use central_link_protocol::{
    CentralCall, CentralCallReply, DataFrame, FrameDirection, LinkFrame, TypedCallResult,
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use collaboration_central_conformance::session_link_scenarios::{
    SESSION_WORKSPACE, session_records,
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport, MessageSystemStatus, test_support::EPOCH,
};

use super::{
    native_work_carrier::{NativeWorkCarrier, application},
    native_work_fixture::start_mac,
};

fn register_request(ordinal: u8) -> Value {
    json!({
        "agentSessionId": format!("burst-work-{ordinal}"),
        "workspaceId": SESSION_WORKSPACE,
        "creator": {"kind":"routerOperator"},
        "agentProgram": "codex",
        "sessionKind": {"kind":"ordinary"},
        "mode": {"kind":"initial"}
    })
}

async fn native_fixture() -> MachineLinkFixture {
    start_session_link_fixture(Arc::new(ManualClock::new(EPOCH.parse().unwrap())))
        .await
        .unwrap()
}

fn sent_register_count(carrier: &NativeWorkCarrier) -> usize {
    carrier
        .to_central
        .snapshot()
        .iter()
        .filter(|frame| {
            matches!(
                application(frame, FrameDirection::ToCentral),
                Some(LinkFrame::Data(DataFrame::CallCentral { request, .. }))
                    if matches!(*request, CentralCall::RegisterFleetSession(_))
            )
        })
        .count()
}

fn replied_register_count(
    frames: &[super::simulated_link::central_receive::ObservedSocketFrame],
) -> usize {
    frames
        .iter()
        .filter(|frame| {
            matches!(
                application(frame, FrameDirection::ToRouter),
                Some(LinkFrame::Data(DataFrame::CentralCallReply { result, .. }))
                    if matches!(
                        *result,
                        TypedCallResult::Answered {
                            reply: CentralCallReply::RegisterFleetSession(_)
                        }
                    )
            )
        })
        .count()
}

async fn assert_concurrent_burst_answers_all(count: u8) {
    let central = native_fixture().await;
    let clock = central.clock.clone();
    let carrier = NativeWorkCarrier::default();
    let (system, _driver_status) = start_mac(&central, carrier.clone()).await;
    let mut status = system.status();
    status
        .wait_for(|found| found.status == MessageSystemStatus::Connected)
        .await
        .unwrap();

    let calls = system.central_calls();
    let deadline = clock.monotonic_now().after(Duration::from_secs(30));

    // Hold replies below the driver reader so the first 8 calls saturate the wire places while
    // every remaining call must wait in line without crossing the wire.
    carrier.hold();
    let mut pending = Vec::with_capacity(usize::from(count));
    let mut immediate_refusals = Vec::new();
    for ordinal in 1..=count {
        let org = central.organization_id.clone();
        let req = serde_json::from_value(register_request(ordinal)).unwrap();
        let calls_ref = calls.clone();
        let mut fut = Box::pin(async move {
            calls_ref
                .call::<RegisterFleetSessionRpc>(org, req, deadline)
                .await
        });
        match poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await {
            Poll::Pending => pending.push(fut),
            Poll::Ready(outcome) => immediate_refusals.push((ordinal, outcome)),
        }
    }
    assert!(
        immediate_refusals.is_empty(),
        "{} of {count} concurrent calls were refused immediately instead of waiting in line: {:?}",
        immediate_refusals.len(),
        immediate_refusals
            .iter()
            .map(|(ord, out)| (*ord, std::mem::discriminant(out)))
            .collect::<Vec<_>>()
    );

    // All 8 places reach Central and Central answers them; calls 9..=count stay off the wire.
    carrier
        .to_driver
        .wait_for(|frames| replied_register_count(frames) == 8)
        .await;
    assert_eq!(
        sent_register_count(&carrier),
        8,
        "at most 8 calls may occupy wire places at once while replies are held"
    );

    // Releasing replies drains the line until every single call is answered.
    carrier.release();
    for (index, fut) in pending.into_iter().enumerate() {
        assert!(
            matches!(fut.await, CentralWorkOutcome::Answered(_)),
            "call {}/{count} must be answered",
            index + 1
        );
    }

    let owner = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let rows = owner.runtime().statement_host();
    assert_eq!(
        rows.read(session_records()).await.unwrap().rows.len(),
        usize::from(count)
    );
    assert_eq!(sent_register_count(&carrier), usize::from(count));

    assert_eq!(system.close().await, CloseReport::Closed);
    drop(owner);
    central.close().await.unwrap();
}

#[tokio::test]
async fn thirteen_concurrent_calls_all_answer_without_exceeding_eight_on_the_wire() {
    assert_concurrent_burst_answers_all(13).await;
}

#[tokio::test]
async fn forty_concurrent_calls_all_answer_without_exceeding_eight_on_the_wire() {
    assert_concurrent_burst_answers_all(40).await;
}
