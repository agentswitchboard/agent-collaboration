//! Tests for T-0220: a mark that passes while a session's wake handover line is running
//! still triggers one catch-up start when that line ends, without waiting a minute.

use router_clock::ClockNow as _;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use router_clock::ManualClock;
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    HandoffReceiptState, InboxStore, MachineLocalStore, WakeHandoff,
};
use tokio::sync::{mpsc, oneshot};

use super::super::super::*;
use super::super::{sqlite_write_failure, test_inbox};
use super::{BASE_MS, GatePort, HeldOffer, insert_wake, machine, session, wait_handoff, wake_msg};
use crate::custody_run_group::CustodyStop;

async fn wait_for_mark_count(faults: &Arc<std::sync::Mutex<TestFaults>>, target: usize) {
    loop {
        if faults.lock().unwrap().marks_started >= target {
            return;
        }
        tokio::task::yield_now().await;
    }
}

/// Polls `rx` until either an offer arrives or `line_exits >= min_exits && running_lines == 0`
/// proves the runner finished handling the line exit without starting a catch-up line.
/// Zero real-time sleeps.
async fn next_offer_before_idle(
    rx: &mut mpsc::UnboundedReceiver<HeldOffer>,
    faults: &Arc<std::sync::Mutex<TestFaults>>,
    min_exits: usize,
) -> Option<HeldOffer> {
    loop {
        if let Ok(offer) = rx.try_recv() {
            return Some(offer);
        }
        let idle = {
            let guard = faults.lock().unwrap();
            guard.line_exits >= min_exits && guard.running_lines == 0
        };
        if idle {
            return rx.try_recv().ok();
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_mark_passing_after_a_deferral_save_restarts_the_session_line_without_moving_the_clock() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let target = session("sess-missed-mark-defer");
    let wake = wake_msg(60, &target, clock.utc_now());
    insert_wake(&inbox, &wake, BASE_MS).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let faults = runner.faults.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();
    assert_eq!(first.request.message_id, wake.message_id);

    let (arrived_tx, arrived_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    faults.lock().unwrap().after_save = Some((arrived_tx, release_rx));

    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    arrived_rx.await.unwrap();

    // Deferral has already been written as Waiting on disk while the line is still running.
    wait_handoff(&inbox, &wake.message_id, |h| h == &WakeHandoff::Waiting).await;

    // Mark 2 arrives and the runner processes it while the line is still held at after_save.
    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    wait_for_mark_count(&faults, 2).await;

    // Let the line finish and exit. Without moving the clock, the wake must be offered again.
    release_tx.send(()).unwrap();
    let second = next_offer_before_idle(&mut rx, &faults, 1).await.expect(
        "wake deferred before mark 2 must be offered again immediately when the line exits",
    );
    assert_eq!(second.request.message_id, wake.message_id);
    assert_eq!(clock.now(), mark2, "retry must not need another clock move");

    second
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &wake.message_id, |h| {
        matches!(
            h,
            WakeHandoff::Seen {
                receipt: HandoffReceiptState::Owed,
                ..
            }
        )
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn a_mark_passing_after_a_failed_save_flushes_the_open_save_without_moving_the_clock() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let target = session("sess-missed-mark-open-save");
    let wake = wake_msg(61, &target, clock.utc_now());
    insert_wake(&inbox, &wake, BASE_MS).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let faults = runner.faults.clone();
    let save_err = sqlite_write_failure(root.path()).await;
    let errors = Arc::new(AtomicUsize::new(0));
    let err_counter = errors.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|_| {
                err_counter.fetch_add(1, Ordering::Relaxed);
            })
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();
    assert_eq!(first.request.message_id, wake.message_id);

    // Fail the deferral save BEFORE writing (row stays Writing on disk), and hold after_save.
    let (arrived_tx, arrived_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    {
        let mut guard = faults.lock().unwrap();
        guard
            .save_faults
            .push_back(SaveFault::BeforeWrite(save_err));
        guard.after_save = Some((arrived_tx, release_rx));
    }

    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    arrived_rx.await.unwrap();
    wait_handoff(&inbox, &wake.message_id, |h| {
        matches!(h, WakeHandoff::Writing { .. })
    })
    .await;

    // Mark 2 arrives while the line is still running (even though row is Writing, not Waiting).
    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    wait_for_mark_count(&faults, 2).await;

    // Release line exit: open save flushes Writing -> Waiting and offers the wake at once.
    release_tx.send(()).unwrap();
    let second = next_offer_before_idle(&mut rx, &faults, 1)
        .await
        .expect("open save from failed write before mark 2 must flush and retry immediately");
    assert_eq!(second.request.message_id, wake.message_id);
    assert_eq!(clock.now(), mark2, "catch-up retry must not move the clock");
    assert!(errors.load(Ordering::Relaxed) >= 1);

    // If the catch-up line's save ALSO fails with no new mark, it must NOT loop: waits for mark 3.
    let second_save_err = sqlite_write_failure(root.path()).await;
    faults
        .lock()
        .unwrap()
        .save_faults
        .push_back(SaveFault::BeforeWrite(second_save_err));
    second
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    assert!(
        next_offer_before_idle(&mut rx, &faults, 2).await.is_none(),
        "new catch-up line began with NoMarkPassed and must not loop on a second failure"
    );

    // Advancing to mark 3 flushes the open save and offers the wake.
    let mark3 = next_mark_after(mark2);
    clock.advance_to(mark3).unwrap();
    let third = rx.recv().await.unwrap();
    assert_eq!(third.request.message_id, wake.message_id);
    third
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &wake.message_id, |h| {
        matches!(
            h,
            WakeHandoff::Seen {
                receipt: HandoffReceiptState::Owed,
                ..
            }
        )
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn a_deferred_wake_with_no_mark_during_its_line_waits_for_the_next_mark() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let target = session("sess-no-missed-mark");
    let wake = wake_msg(62, &target, clock.utc_now());
    insert_wake(&inbox, &wake, BASE_MS).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let faults = runner.faults.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();
    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();

    // No mark passed during the line: once the line exits, no immediate retry is offered.
    assert!(
        next_offer_before_idle(&mut rx, &faults, 1).await.is_none(),
        "deferred wake with no intervening mark must wait for the next mark"
    );
    assert_eq!(clock.now(), mark1);

    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    let second = rx.recv().await.unwrap();
    assert_eq!(second.request.message_id, wake.message_id);
    second
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &wake.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn a_mark_passed_during_a_line_does_not_restart_after_stop() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let target = session("sess-missed-mark-stop");
    let wake = wake_msg(63, &target, clock.utc_now());
    insert_wake(&inbox, &wake, BASE_MS).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let faults = runner.faults.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();

    let (arrived_tx, arrived_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    faults.lock().unwrap().after_save = Some((arrived_tx, release_rx));
    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    arrived_rx.await.unwrap();

    // Mark 2 passes while the line is held, then stop is requested before the line exits.
    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    wait_for_mark_count(&faults, 2).await;

    stop.request();
    release_tx.send(()).unwrap();
    task.await.unwrap();

    assert!(
        rx.try_recv().is_err(),
        "no catch-up line may start after stop"
    );
    wait_handoff(&inbox, &wake.message_id, |h| h == &WakeHandoff::Waiting).await;
}

#[tokio::test]
async fn a_failed_catch_up_scan_reports_and_waits_for_the_next_mark() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let target = session("sess-missed-mark-scan-fail");
    let wake = wake_msg(64, &target, clock.utc_now());
    insert_wake(&inbox, &wake, BASE_MS).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let faults = runner.faults.clone();
    let scan_err = sqlite_write_failure(root.path()).await;
    let errors = Arc::new(AtomicUsize::new(0));
    let err_counter = errors.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|_| {
                err_counter.fetch_add(1, Ordering::Relaxed);
            })
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();

    let (arrived_tx, arrived_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    faults.lock().unwrap().after_save = Some((arrived_tx, release_rx));
    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    arrived_rx.await.unwrap();

    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    wait_for_mark_count(&faults, 2).await;

    // Fail the catch-up scan inside handle_line_exit: error reported, waits for mark 3.
    faults.lock().unwrap().scan_failures.push_back(scan_err);
    release_tx.send(()).unwrap();
    assert!(
        next_offer_before_idle(&mut rx, &faults, 1).await.is_none(),
        "failed catch-up scan must not loop and must wait for the next mark"
    );
    assert_eq!(errors.load(Ordering::Relaxed), 1);

    let mark3 = next_mark_after(mark2);
    clock.advance_to(mark3).unwrap();
    let second = rx.recv().await.unwrap();
    assert_eq!(second.request.message_id, wake.message_id);
    second
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &wake.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn a_failed_scan_at_the_mark_still_restarts_a_running_line_when_it_ends() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let target = session("sess-missed-mark-scan-fail-at-mark");
    let wake = wake_msg(65, &target, clock.utc_now());
    insert_wake(&inbox, &wake, BASE_MS).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let faults = runner.faults.clone();
    let scan_err = sqlite_write_failure(root.path()).await;
    let errors = Arc::new(AtomicUsize::new(0));
    let err_counter = errors.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|_| {
                err_counter.fetch_add(1, Ordering::Relaxed);
            })
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();
    assert_eq!(first.request.message_id, wake.message_id);

    let (arrived_tx, arrived_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    faults.lock().unwrap().after_save = Some((arrived_tx, release_rx));
    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    arrived_rx.await.unwrap();

    // Fail the scan at mark 2 itself while the line is still running.
    // start_mark_lines must already have marked the running session before scanning.
    faults.lock().unwrap().scan_failures.push_back(scan_err);
    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    wait_for_mark_count(&faults, 2).await;
    assert_eq!(
        errors.load(Ordering::Relaxed),
        1,
        "mark 2 scan failure must be reported"
    );

    // Releasing the line must still offer the wake immediately without moving the clock.
    release_tx.send(()).unwrap();
    let second = next_offer_before_idle(&mut rx, &faults, 1)
        .await
        .expect("running line marked before a failed mark scan must still catch up when it ends");
    assert_eq!(second.request.message_id, wake.message_id);
    assert_eq!(
        clock.now(),
        mark2,
        "catch-up offer after a failed mark scan must not wait for another mark"
    );
    second
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &wake.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    task.await.unwrap();
}
