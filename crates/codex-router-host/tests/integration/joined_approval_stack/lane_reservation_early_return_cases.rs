//! Regression tests for T-0166 Change 1: `registered_rx.changed()` hitting either early return
//! in `sync_registered` must keep the waiting place reservation alive so freeing a place dispatches
//! the approval immediately without moving the clock.

use std::time::Duration;

use router_clock::RuntimeClock as _;
use switchboard_approval_ports::ApprovalCustodyPort as _;

use super::{JoinedHarness, make_registered_connection, yield_turns};

#[tokio::test]
async fn registered_rx_change_hitting_unavailable_link_early_return_keeps_reservation() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (_w, ask) = h
        .make_ask(10, "Survives unavailable-link early return")
        .expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;
    assert_eq!(h.custody.next_call_attempt(), before);

    // Temporarily make `registered_work_link()` return Err without retiring `h.attempt`,
    // then trigger `registered_rx.changed()` so `sync_registered` takes early return 1.
    h.central_calls.end_enrollment_for_test();
    h.reg_tx.send_replace(Some(h.registered.clone()));
    yield_turns(32).await;

    // Restore the open work link for `h.attempt` and free a place without moving the clock.
    h.central_calls.new_binding_for_test();
    h.central_calls.open_registered_for_test(
        h.clock.clone(),
        h.attempt.clone(),
        h.enrollment.clone(),
    );
    let clock_before = h.clock.monotonic_now();
    drop(blockers.remove(0));
    for _ in 0..128 {
        if h.custody.next_call_attempt() == before + 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        h.custody.next_call_attempt(),
        before + 1,
        "approval waiting on a reservation must go out after sync_registered early return 1"
    );
    assert_eq!(h.clock.monotonic_now(), clock_before);
    drop(blockers);
    h.shutdown().await;
}

#[tokio::test]
async fn registered_rx_change_hitting_same_connection_early_return_keeps_reservation() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (_w, ask) = h
        .make_ask(11, "Survives same-connection early return")
        .expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;
    assert_eq!(h.custody.next_call_attempt(), before);

    // Point `central_calls`'s gate at a different attempt without retiring `h.attempt`, so
    // `registered_rx.changed()` misses the renewal guard, passes `registered_work_link()`,
    // and hits `sync_registered`'s same-connection early return 2.
    let (other_attempt, _) =
        make_registered_connection(&h.clock, &h.enrollment, &h.router_run).expect("other attempt");
    h.central_calls.end_enrollment_for_test();
    h.central_calls.new_binding_for_test();
    h.central_calls
        .open_registered_for_test(h.clock.clone(), other_attempt, h.enrollment.clone());
    h.reg_tx.send_replace(Some(h.registered.clone()));
    yield_turns(32).await;

    // Restore `h.attempt` on the lane and free a place without moving the clock.
    h.central_calls.end_enrollment_for_test();
    h.central_calls.new_binding_for_test();
    h.central_calls.open_registered_for_test(
        h.clock.clone(),
        h.attempt.clone(),
        h.enrollment.clone(),
    );
    let clock_before = h.clock.monotonic_now();
    drop(blockers.remove(0));
    for _ in 0..128 {
        if h.custody.next_call_attempt() == before + 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        h.custody.next_call_attempt(),
        before + 1,
        "approval waiting on a reservation must go out after sync_registered early return 2"
    );
    assert_eq!(h.clock.monotonic_now(), clock_before);
    drop(blockers);
    h.shutdown().await;
}
