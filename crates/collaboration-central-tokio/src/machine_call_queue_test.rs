#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::time::Duration;

use central_link_protocol::{
    DataFrame, HandledMacCalls, LinkFrame, MacCall, MacCallAddress, MacCallKind, MacCapabilities,
    schedule_rpc::{StartScheduleRun, start_schedule_run_envelope},
};
use router_clock::{ManualClock, RuntimeClock};
use tokio_util::sync::CancellationToken;

use super::*;

#[tokio::test]
async fn start_schedule_run_frame_at_stamps_remaining_reply_budget_after_queue_delay() {
    let clock = ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap());
    let ended = CancellationToken::new();
    let (sender, mut receiver) = channel(ended);
    let handled = HandledMacCalls::try_from(vec![MacCallKind::StartScheduleRun]).unwrap();
    receiver
        .announce_capabilities(MacCapabilities {
            handled_calls: handled,
        })
        .unwrap();

    let organization_id: OrganizationId = "019a0000-0000-7000-8000-000000000001"
        .to_owned()
        .try_into()
        .unwrap();
    let machine_id: MachineId = "019a0000-0000-7000-8000-000000000002".parse().unwrap();
    let start = StartScheduleRun {
        fresh_launch: None,
        run_id: "019a0000-0000-7000-8000-000000000003"
            .to_owned()
            .try_into()
            .unwrap(),
        schedule_id: "019a0000-0000-7000-8000-000000000004".parse().unwrap(),
        attempt: workspace_model::s4b_schedule_wire::StartAttempt::AT_MARK,
        due_at: clock.utc_now(),
        machine_id,
        session_id: "session-delay".parse().unwrap(),
        frozen_instruction: "run".to_owned().try_into().unwrap(),
        run_timeout_seconds: 300.try_into().unwrap(),
        open_if_unloaded: Default::default(),
        reply_budget_ms: None,
    };
    let request = MacCall::StartScheduleRun(start_schedule_run_envelope(organization_id, start));
    let address = MacCallAddress::from(&request);
    let deadline = clock.monotonic_now().after(Duration::from_secs(5));
    let correlation = FreshCorrelationId::mint_at(clock.utc_now().timestamp_millis());
    let slots = sender
        .calls
        .capacity
        .clone()
        .try_acquire_many_owned(u32::try_from(sender.calls.capacity.available_permits()).unwrap())
        .unwrap();
    assert!(matches!(
        sender.enqueue_schedule(correlation, deadline, request.clone(), address.clone()),
        Err(fleet_rpc::ScheduleCallFailure::CentralBusy)
    ));
    drop(slots);
    let correlation = FreshCorrelationId::mint_at(clock.utc_now().timestamp_millis());
    let _pending = sender
        .enqueue_schedule(correlation, deadline, request, address)
        .unwrap();

    // Simulate a 3.5-second outbound delay before the socket writes the frame.
    clock.advance(Duration::from_millis(3500)).unwrap();
    let queued = receiver.queue.recv().await.unwrap();
    let LinkFrame::Data(DataFrame::CallMac { request, .. }) =
        queued.frame_at(clock.monotonic_now())
    else {
        panic!("expected CallMac data frame");
    };
    let MacCall::StartScheduleRun(envelope) = *request else {
        panic!("expected StartScheduleRun");
    };
    assert_eq!(envelope.body.reply_budget_ms, Some(1500));
}

#[tokio::test]
async fn start_write_classifies_held_write_past_deadline_as_answer_lost() {
    let clock = ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap());
    let ended = CancellationToken::new();
    let (sender, mut receiver) = channel(ended);
    let handled = HandledMacCalls::try_from(vec![MacCallKind::StartScheduleRun]).unwrap();
    receiver
        .announce_capabilities(MacCapabilities {
            handled_calls: handled,
        })
        .unwrap();

    let organization_id: OrganizationId = "019a0000-0000-7000-8000-000000000001"
        .to_owned()
        .try_into()
        .unwrap();
    let machine_id: MachineId = "019a0000-0000-7000-8000-000000000002".parse().unwrap();
    let start = StartScheduleRun {
        fresh_launch: None,
        run_id: "019a0000-0000-7000-8000-000000000005"
            .to_owned()
            .try_into()
            .unwrap(),
        schedule_id: "019a0000-0000-7000-8000-000000000006".parse().unwrap(),
        attempt: workspace_model::s4b_schedule_wire::StartAttempt::AT_MARK,
        due_at: clock.utc_now(),
        machine_id,
        session_id: "session-backpressure".parse().unwrap(),
        frozen_instruction: "run".to_owned().try_into().unwrap(),
        run_timeout_seconds: 300.try_into().unwrap(),
        open_if_unloaded: Default::default(),
        reply_budget_ms: None,
    };
    let request = MacCall::StartScheduleRun(start_schedule_run_envelope(organization_id, start));
    let address = MacCallAddress::from(&request);
    let deadline = clock.monotonic_now().after(Duration::from_secs(5));
    let correlation = FreshCorrelationId::mint_at(clock.utc_now().timestamp_millis());
    let pending = sender
        .enqueue(correlation, deadline, request, address)
        .unwrap();

    // First write poll begins at t = 2s (advisory budget stamped at 3000ms), then socket
    // backpressure holds the write past the 5s deadline. Central MUST classify as AnswerLost
    // (preserving same-attempt recovery so late arrival on the Mac settles safely).
    clock.advance(Duration::from_secs(2)).unwrap();
    let queued = receiver.queue.recv().await.unwrap();
    let LinkFrame::Data(DataFrame::CallMac { request, .. }) =
        queued.frame_at(clock.monotonic_now())
    else {
        panic!("expected CallMac data frame");
    };
    let MacCall::StartScheduleRun(envelope) = *request else {
        panic!("expected StartScheduleRun");
    };
    assert_eq!(envelope.body.reply_budget_ms, Some(3000));
    assert!(queued.write.start(&clock, queued.deadline()));

    clock.advance(Duration::from_secs(3)).unwrap();
    assert_eq!(pending.wait(&clock).await, Err(CallFailure::AnswerLost));
}
