//! Deterministic unit proof for T-0166 lane queuing, every place-freeing wakeup path,
//! closing-link guard, equal-deadline endings, and `submit_with_place` failure cleanup.

use std::{
    future::{Future, poll_fn},
    pin::Pin,
    sync::Arc,
    task::Poll,
    time::Duration,
};

use central_link_protocol::{
    CentralCallReply, LinkCallRefusal, MacWorkCall, MacWorkRpc, TypedCallResult,
    session_lifecycle_rpc::EndFleetSessionRpc,
};
use futures_util::FutureExt;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::json;

use super::super::{AcceptedCentralCall, RegisteredWorkLink};
use super::{
    CALL_CAPACITY, CallAdmissionRefusal, CallEnding, CallNotReached, CallSettlement,
    CentralCallHandle, CentralCallSubmission, WireWriteFence, connection_attempt, lane_enrollment,
};

fn end_req(ordinal: u8) -> MacWorkCall {
    EndFleetSessionRpc::work_request(
        serde_json::from_value(json!("019f0000-0000-7000-8000-000000000001")).unwrap(),
        serde_json::from_value(json!({
            "target": {
                "kind": "centralId",
                "sessionId": format!("019f0000-0000-7000-8000-0000000000{ordinal:02x}"),
                "attachmentGeneration": 1
            },
            "cause": {"kind": "givenUp"}
        }))
        .unwrap(),
    )
}

fn end_reply() -> CentralCallReply {
    serde_json::from_value(json!({
        "call": "endFleetSession",
        "envelope": {
            "target": "019f0000-0000-7000-8000-000000000001",
            "body": {"result": "noSuchSession"}
        }
    }))
    .unwrap()
}

fn setup_lane() -> (
    Arc<ManualClock>,
    CentralCallHandle,
    central_link_client::ConnectionAttempt,
    RegisteredWorkLink,
) {
    let (clock, enrollment) = lane_enrollment();
    let attempt = connection_attempt(&clock, &enrollment);
    let calls = CentralCallHandle::default();
    calls.attach_clock(clock.clone());
    calls.registered(attempt.clone(), Some(enrollment));
    let link = calls.registered_work_link().unwrap();
    (clock, calls, attempt, link)
}

fn accept(
    calls: &CentralCallHandle,
    req: MacWorkCall,
    deadline: ClockInstant,
) -> AcceptedCentralCall {
    match calls.submit(req, deadline) {
        CentralCallSubmission::Accepted(receipt) => receipt,
        CentralCallSubmission::RefusedByLink(r) => panic!("unexpected link refusal: {r:?}"),
        CentralCallSubmission::NotReached(r) => panic!("unexpected not reached: {r:?}"),
    }
}

async fn poll_once<F: Future + Unpin>(fut: &mut F) -> Poll<F::Output> {
    poll_fn(|cx| Poll::Ready(Pin::new(&mut *fut).poll(cx))).await
}

#[tokio::test]
async fn answer_frees_place_and_wakes_next_in_line() {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    let mut correlations = Vec::new();
    for _ in 0..CALL_CAPACITY {
        let write = calls.begin_write(&attempt, now, &fence).unwrap();
        correlations.push(write.correlation().clone());
        write.flushed();
    }
    let ninth = accept(&calls, end_req(9), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    calls.answer(
        &attempt,
        &correlations[0],
        TypedCallResult::Answered { reply: end_reply() },
        now,
    );
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "answer must wake the writer for the 9th call with no other traffic"
    );
    let write9 = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(write9.correlation(), &ninth.key.correlation);
    write9.flushed();
    drop(receipts);
    drop(ninth);
}

#[tokio::test]
async fn watch_deadlines_expiring_eight_written_calls_wakes_ninth_with_no_other_traffic() {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let short = now.after(Duration::from_secs(2));
    let long = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let watcher_calls = calls.clone();
    let watcher_clock = clock.clone();
    let watcher = tokio::spawn(async move {
        watcher_calls.watch_deadlines(watcher_clock.as_ref()).await;
    });

    let receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), short))
        .collect();
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let ninth = accept(&calls, end_req(9), long);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    // Advance only the clock so ONLY watch_deadlines expires the 8 Written calls.
    clock.advance(Duration::from_secs(2)).unwrap();
    ready.await;
    assert_eq!(calls.0.lock().held_place_count(), 1);
    for receipt in receipts {
        assert!(matches!(
            receipt.resolve().now_or_never(),
            Some(CallSettlement::AnswerLost(CallEnding::Deadline))
        ));
    }
    let write9 = calls
        .begin_write(&attempt, clock.monotonic_now(), &fence)
        .unwrap();
    assert_eq!(write9.correlation(), &ninth.key.correlation);
    write9.flushed();
    watcher.abort();
    drop(ninth);
}

#[tokio::test]
async fn caller_drop_on_written_call_wakes_next_in_line() {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let ninth = accept(&calls, end_req(9), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    drop(receipts.remove(0));
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "dropping a Written caller must wake the writer for the 9th call"
    );
    let write9 = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(write9.correlation(), &ninth.key.correlation);
    write9.flushed();
    drop(receipts);
    drop(ninth);
}

#[tokio::test]
async fn pre_flush_write_failure_wakes_next_in_line() {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    let failing_write = calls.begin_write(&attempt, now, &fence).unwrap();
    for _ in 1..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let ninth = accept(&calls, end_req(9), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    // Fail the write before any byte crosses the fence.
    failing_write.ended(CallEnding::InvalidFrame);
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "pre-flush write failure must free the place and wake the 9th call"
    );
    let write9 = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(write9.correlation(), &ninth.key.correlation);
    write9.flushed();
    drop(receipts);
    drop(ninth);
}

#[tokio::test]
async fn caller_drop_during_writing_then_flush_wakes_next_in_line() {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    let writing = calls.begin_write(&attempt, now, &fence).unwrap();
    for _ in 1..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let ninth = accept(&calls, end_req(9), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    // Caller gives up while Writing: slot stays held until flush completes.
    drop(receipts.remove(0));
    assert!(poll_once(&mut ready).await.is_pending());

    writing.flushed();
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "flush of a Writing call whose caller already dropped must free the place and wake the 9th call"
    );
    let write9 = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(write9.correlation(), &ninth.key.correlation);
    write9.flushed();
    drop(receipts);
    drop(ninth);
}

#[tokio::test]
async fn dropped_reserved_place_wakes_next_in_line() {
    let (clock, calls, attempt, link) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let reservation = calls.reserve_place(&link).unwrap();
    let behind_reservation = accept(&calls, end_req(10), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    // Freeing 1 place goes to the FIFO reservation first, not to the call behind it.
    drop(receipts.remove(0));
    let place = reservation
        .wait()
        .await
        .expect("reservation gets first freed place");
    assert!(poll_once(&mut ready).await.is_pending());

    // Dropping the unused ReservedPlace passes the place straight to the call behind it.
    drop(place);
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "dropping an unused ReservedPlace must wake the next call in line"
    );
    let write_next = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(
        write_next.correlation(),
        &behind_reservation.key.correlation
    );
    write_next.flushed();
    drop(receipts);
    drop(behind_reservation);
}

#[tokio::test]
async fn dropped_waiting_reservation_skips_to_next_in_line() {
    let (clock, calls, attempt, link) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let reservation = calls.reserve_place(&link).unwrap();
    let behind = accept(&calls, end_req(10), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    // Drop the reservation before its turn arrives; freeing a slot skips straight to `behind`.
    drop(reservation);
    drop(receipts.remove(0));
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "a dropped waiting reservation must be skipped so the next call in line gets the place"
    );
    let write_next = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(write_next.correlation(), &behind.key.correlation);
    write_next.flushed();
    drop(receipts);
    drop(behind);
}

#[tokio::test]
async fn link_about_to_close_gives_no_more_places() {
    let (clock, calls, attempt, link) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let mut reservation = calls.reserve_place(&link).unwrap();
    let waiting_call = accept(&calls, end_req(11), deadline);

    calls.request_retirement(&link);
    // Freeing a place while close_requested is set must give NO place to either waiter.
    drop(receipts.remove(0));
    assert!(reservation.ready.try_recv().is_err());
    assert_eq!(calls.0.lock().held_place_count(), CALL_CAPACITY - 1);

    calls.retire(&attempt, CallEnding::SettingsChanged);
    assert!(reservation.wait().await.is_none());
    assert!(matches!(
        waiting_call.resolve().await,
        CallSettlement::NotReached(CallNotReached::Ended(CallEnding::SettingsChanged))
    ));
    drop(receipts);
}

#[tokio::test]
async fn in_line_deadline_settles_as_wait_timeout_without_blocking_next_even_at_same_instant_as_written_deadline()
 {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let t_short = now.after(Duration::from_secs(5));
    let t_long = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts = Vec::new();
    receipts.push(accept(&calls, end_req(0), t_short));
    for i in 1..CALL_CAPACITY {
        receipts.push(accept(&calls, end_req(u8::try_from(i).unwrap()), t_long));
    }
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let in_line_short = accept(&calls, end_req(9), t_short);
    let in_line_long = accept(&calls, end_req(10), t_long);

    let watcher_calls = calls.clone();
    let watcher_clock = clock.clone();
    let watcher = tokio::spawn(async move {
        watcher_calls.watch_deadlines(watcher_clock.as_ref()).await;
    });
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    // Advance to t_short: call 0 (Written) and call 9 (InLine) share the exact same deadline.
    clock.advance(Duration::from_secs(5)).unwrap();
    ready.await;
    assert!(matches!(
        in_line_short.resolve().await,
        CallSettlement::NotReached(CallNotReached::WaitLineDeadline)
    ));
    assert!(matches!(
        receipts.remove(0).resolve().await,
        CallSettlement::AnswerLost(CallEnding::Deadline)
    ));
    // Call 10 must get the place freed by call 0 without being blocked by call 9.
    let write10 = calls
        .begin_write(&attempt, clock.monotonic_now(), &fence)
        .unwrap();
    assert_eq!(write10.correlation(), &in_line_long.key.correlation);
    write10.flushed();
    watcher.abort();
    drop(receipts);
    drop(in_line_long);
}

#[tokio::test]
async fn submit_with_place_drops_place_on_deadline_or_closed_link_and_wakes_next() {
    let (clock, calls, attempt, link) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let mut receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    for _ in 0..CALL_CAPACITY {
        calls.begin_write(&attempt, now, &fence).unwrap().flushed();
    }
    let reservation = calls.reserve_place(&link).unwrap();
    let next_call = accept(&calls, end_req(12), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));

    drop(receipts.remove(0));
    let place = reservation.wait().await.expect("place granted");
    assert!(poll_once(&mut ready).await.is_pending());

    // Already-past deadline causes submit_with_place to return Ended(Deadline) and free the place.
    assert!(matches!(
        calls.submit_with_place(place, &link, end_req(13), now),
        CentralCallSubmission::NotReached(CallNotReached::Ended(CallEnding::Deadline))
    ));
    assert!(
        poll_once(&mut ready).await.is_ready(),
        "failed submit_with_place must release its place to the next waiter"
    );
    let write_next = calls.begin_write(&attempt, now, &fence).unwrap();
    assert_eq!(write_next.correlation(), &next_call.key.correlation);
    write_next.flushed();

    // Closed link rejects submit_with_place with Unavailable and leaves zero held places.
    drop(receipts);
    drop(next_call);
    let res2 = calls.reserve_place(&link).unwrap();
    let place2 = res2.wait().await.expect("free place granted immediately");
    calls.retire(&attempt, CallEnding::TransportLost);
    assert!(matches!(
        calls.submit_with_place(place2, &link, end_req(14), deadline),
        CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable)
    ));
    assert_eq!(calls.0.lock().held_place_count(), 0);
}

#[tokio::test]
async fn central_refusal_on_written_call_frees_place_and_wakes_next() {
    let (clock, calls, attempt, _) = setup_lane();
    let now = clock.monotonic_now();
    let deadline = now.after(Duration::from_secs(30));
    let fence = WireWriteFence::new(clock.clone());

    let receipts: Vec<_> = (0..CALL_CAPACITY)
        .map(|i| accept(&calls, end_req(u8::try_from(i).unwrap()), deadline))
        .collect();
    let mut correlations = Vec::new();
    for _ in 0..CALL_CAPACITY {
        let w = calls.begin_write(&attempt, now, &fence).unwrap();
        correlations.push(w.correlation().clone());
        w.flushed();
    }
    let ninth = accept(&calls, end_req(9), deadline);
    let mut ready = Box::pin(calls.ready_to_write(&attempt));
    assert!(poll_once(&mut ready).await.is_pending());

    calls.answer(
        &attempt,
        &correlations[0],
        TypedCallResult::Refused {
            reason: LinkCallRefusal::WrongTarget,
        },
        now,
    );
    assert!(poll_once(&mut ready).await.is_ready());
    drop(receipts);
    drop(ninth);
}
