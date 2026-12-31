//! Concurrent per-session wake handover, within-mark per-session lines, unsettled blocking,
//! and startup recovery retry tests (T-0188 sections A and B).

use router_clock::ClockNow as _;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use router_clock::ManualClock;
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    HandoffCommit, HandoffReceiptState, InboxDecision, InboxOfferExpiry, InboxStore,
    MachineLocalStore, NoticeAttemptId, WakeHandoff,
};
use tokio::sync::{mpsc, oneshot};
use workspace_ids::{MachineId, MessageId, SessionRef, WakeId};
use workspace_model::{
    PostText,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

use super::super::*;
use super::{sqlite_write_failure, test_inbox};
use crate::custody_run_group::CustodyStop;

pub(super) const BASE_MS: i64 = 1_763_380_800_000;

pub(super) struct HeldOffer {
    pub(super) request: WakeDeliveryRequest,
    pub(super) complete: oneshot::Sender<Result<WakeHandoverOutcome, WakeHandoverUncertain>>,
}

pub(super) struct GatePort(pub(super) mpsc::UnboundedSender<HeldOffer>);

impl WakeDeliveryPort for GatePort {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            let (complete, outcome) = oneshot::channel();
            let _ = self.0.send(HeldOffer { request, complete });
            match outcome.await {
                Ok(answer) => answer,
                Err(_) => Err(WakeHandoverUncertain),
            }
        })
    }
}

pub(super) fn machine() -> MachineId {
    "019f0000-0000-7000-8000-000000000051".parse().unwrap()
}

pub(super) fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: machine(),
        session_id: name.parse().unwrap(),
    }
}

fn wake_id() -> WakeId {
    "019f0000-0000-7000-8000-000000000052".parse().unwrap()
}

fn msg_id(n: u16) -> MessageId {
    format!("019f0000-0000-7000-8000-00000001{n:04x}")
        .parse()
        .unwrap()
}

pub(super) fn wake_msg(n: u16, target: &SessionRef, at: Timestamp) -> MessageRecord {
    MessageRecord::queued_central(
        msg_id(n),
        target.clone(),
        MessageBody::Wake {
            wake_id: wake_id(),
            text: PostText::try_from(format!("wake {n}")).unwrap(),
            delivery: Some(MessageDelivery::Auto),
            generation_guard: None,
        },
        at,
    )
}

pub(super) async fn insert_wake(
    inbox: &SharedRecipientInbox,
    msg: &MessageRecord,
    arrival_ms: i64,
) {
    inbox
        .lock()
        .await
        .store
        .record_delivery(
            msg,
            InboxDecision::Accepted,
            arrival_ms,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
}

async fn wait_handoff(
    inbox: &SharedRecipientInbox,
    id: &MessageId,
    check: impl Fn(&WakeHandoff) -> bool,
) {
    loop {
        let scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
        assert!(scan.corrupt_rows.is_empty());
        if scan
            .healthy
            .iter()
            .any(|row| &row.message_id == id && check(&row.handoff))
        {
            return;
        }
        tokio::task::yield_now().await;
    }
}

async fn yield_turns() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn three_waiting_wakes_for_one_session_go_out_in_order_within_one_mark() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let sess = session("sess-line");
    let w1 = wake_msg(1, &sess, clock.utc_now());
    let w2 = wake_msg(2, &sess, clock.utc_now());
    let w3 = wake_msg(3, &sess, clock.utc_now());
    insert_wake(&inbox, &w1, BASE_MS).await;
    insert_wake(&inbox, &w2, BASE_MS + 1).await;
    insert_wake(&inbox, &w3, BASE_MS + 2).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let at_mark1 = clock.now();

    for expected in [&w1, &w2, &w3] {
        let offer = rx.recv().await.unwrap();
        assert_eq!(offer.request.message_id, expected.message_id);
        assert_eq!(clock.now(), at_mark1, "clock must not move within the mark");
        assert!(
            rx.try_recv().is_err(),
            "only one wake in flight per session"
        );
        offer
            .complete
            .send(Ok(WakeHandoverOutcome::Accepted {
                accepted_at: clock.utc_now(),
            }))
            .unwrap();
    }
    wait_handoff(&inbox, &w3.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;
    yield_turns().await;
    assert!(rx.try_recv().is_err());

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn deferred_first_wake_does_not_hold_up_second_and_third_and_retries_at_next_mark() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let sess = session("sess-defer-line");
    let w1 = wake_msg(4, &sess, clock.utc_now());
    let w2 = wake_msg(5, &sess, clock.utc_now());
    let w3 = wake_msg(6, &sess, clock.utc_now());
    insert_wake(&inbox, &w1, BASE_MS).await;
    insert_wake(&inbox, &w2, BASE_MS + 1).await;
    insert_wake(&inbox, &w3, BASE_MS + 2).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let at_mark1 = clock.now();

    let o1 = rx.recv().await.unwrap();
    assert_eq!(o1.request.message_id, w1.message_id);
    o1.complete.send(Ok(WakeHandoverOutcome::Deferred)).unwrap();

    let o2 = rx.recv().await.unwrap();
    assert_eq!(o2.request.message_id, w2.message_id);
    assert_eq!(clock.now(), at_mark1);
    o2.complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();

    let o3 = rx.recv().await.unwrap();
    assert_eq!(o3.request.message_id, w3.message_id);
    assert_eq!(clock.now(), at_mark1);
    o3.complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();

    wait_handoff(&inbox, &w3.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;
    yield_turns().await;
    assert!(
        rx.try_recv().is_err(),
        "deferred w1 must not be offered a second time within mark 1"
    );

    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    let retry_w1 = rx.recv().await.unwrap();
    assert_eq!(retry_w1.request.message_id, w1.message_id);
    retry_w1
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &w1.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn a_slow_session_does_not_block_another_and_its_line_starts_as_soon_as_it_ends() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let sess_a = session("sess-a");
    let sess_b = session("sess-b");
    let a1 = wake_msg(10, &sess_a, clock.utc_now());
    let a2 = wake_msg(11, &sess_a, clock.utc_now());
    let b1 = wake_msg(12, &sess_b, clock.utc_now());
    let b2 = wake_msg(13, &sess_b, clock.utc_now());
    insert_wake(&inbox, &a1, BASE_MS).await;
    insert_wake(&inbox, &a2, BASE_MS + 1).await;
    insert_wake(&inbox, &b1, BASE_MS + 2).await;
    insert_wake(&inbox, &b2, BASE_MS + 3).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let o1 = rx.recv().await.unwrap();
    let o2 = rx.recv().await.unwrap();
    let (offer_a1, offer_b1) = if o1.request.message_id == a1.message_id {
        (o1, o2)
    } else {
        (o2, o1)
    };
    assert_eq!(offer_a1.request.message_id, a1.message_id);
    assert_eq!(offer_b1.request.message_id, b1.message_id);
    assert!(rx.try_recv().is_err(), "a2 and b2 must wait behind a1/b1");

    // b2 starts immediately once b1 ends within mark 1, while a1 is still in flight.
    offer_b1
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    let offer_b2 = rx.recv().await.unwrap();
    assert_eq!(offer_b2.request.message_id, b2.message_id);
    assert_eq!(clock.now(), mark1);
    assert!(!offer_a1.complete.is_closed());
    offer_b2
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &b2.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    // Advance across mark 2 while a1 is still running: mark 2 refreshes a's line without
    // starting a2 prematurely, and a2 starts at once as soon as a1 finishes.
    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    yield_turns().await;
    assert!(rx.try_recv().is_err(), "a2 must wait while a1 is in flight");
    offer_a1
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    let offer_a2 = rx.recv().await.unwrap();
    assert_eq!(offer_a2.request.message_id, a2.message_id);
    assert_eq!(clock.now(), mark2, "a2 starts immediately when a1 ends");
    offer_a2
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &a2.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn an_unsettled_deferral_keeps_its_session_blocked_so_a_newer_wake_cannot_overtake_it() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let sess_a = session("sess-order");
    let w1 = wake_msg(20, &sess_a, clock.utc_now());
    let w2 = wake_msg(21, &sess_a, clock.utc_now());
    insert_wake(&inbox, &w1, BASE_MS).await;
    insert_wake(&inbox, &w2, BASE_MS + 1).await;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let err = sqlite_write_failure(root.path()).await;
    runner
        .faults
        .lock()
        .unwrap()
        .save_faults
        .push_back(SaveFault::ReopenOnly(err));
    let errors = Arc::new(AtomicUsize::new(0));
    let err_count = errors.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|_| {
                err_count.fetch_add(1, Ordering::Relaxed);
            })
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let first = rx.recv().await.unwrap();
    assert_eq!(first.request.message_id, w1.message_id);
    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    while errors.load(Ordering::Relaxed) == 0 {
        tokio::task::yield_now().await;
    }
    yield_turns().await;
    assert!(
        rx.try_recv().is_err(),
        "unsaved end for w1 must block w2 from starting"
    );

    let mark2 = next_mark_after(mark1);
    clock.advance_to(mark2).unwrap();
    let retried = rx.recv().await.unwrap();
    assert_eq!(
        retried.request.message_id, w1.message_id,
        "w2 must never overtake an unsettled older w1"
    );
    retried
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    let next = rx.recv().await.unwrap();
    assert_eq!(next.request.message_id, w2.message_id);
    next.complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();
    wait_handoff(&inbox, &w2.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    task.await.unwrap();
}

#[tokio::test]
async fn startup_writing_recovery_retries_at_marks_before_starting_any_handover() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let sess_a = session("sess-rec-a");
    let sess_b = session("sess-rec-b");
    let crashed = wake_msg(30, &sess_a, clock.utc_now());
    let waiting = wake_msg(31, &sess_b, clock.utc_now());
    insert_wake(&inbox, &crashed, BASE_MS).await;
    insert_wake(&inbox, &waiting, BASE_MS + 1).await;
    assert_eq!(
        inbox
            .lock()
            .await
            .store
            .compare_and_set_wake_handoff(
                &crashed.message_id,
                &sess_a,
                WakeHandoff::Waiting,
                WakeHandoff::Writing {
                    attempt: NoticeAttemptId::mint(clock.utc_now()),
                },
                clock.utc_now(),
            )
            .await
            .unwrap(),
        HandoffCommit::Committed
    );

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(GatePort(tx))),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let scan_failure = sqlite_write_failure(root.path()).await;
    runner
        .faults
        .lock()
        .unwrap()
        .scan_failures
        .push_back(scan_failure);
    let errors = Arc::new(AtomicUsize::new(0));
    let err_count = errors.clone();
    let task = tokio::spawn(async move {
        runner
            .run(|_| {
                err_count.fetch_add(1, Ordering::Relaxed);
            })
            .await;
    });

    while errors.load(Ordering::Relaxed) == 0 {
        tokio::task::yield_now().await;
    }
    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    let offered = rx.recv().await.unwrap();
    assert_eq!(offered.request.message_id, waiting.message_id);
    offered
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now(),
        }))
        .unwrap();

    stop.request();
    task.await.unwrap();
    let scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty());
    let crashed_row = scan
        .healthy
        .iter()
        .find(|r| r.message_id == crashed.message_id)
        .unwrap();
    assert_eq!(
        crashed_row.handoff,
        WakeHandoff::NotKnown {
            receipt: HandoffReceiptState::Owed
        }
    );
}

#[path = "wake_handover_line_test.rs"]
mod line_tests;

#[path = "wake_handover_missed_mark_test.rs"]
mod missed_mark_tests;

#[path = "wake_handover_property_test.rs"]
mod property_tests;
