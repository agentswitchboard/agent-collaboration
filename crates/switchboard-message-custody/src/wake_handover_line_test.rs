//! Per-session task tests for wake handover (T-0188 CHANGE-2): lock-circle freedom,
//! claim-write error recovery, stop at every point of a line, and session-closed refusal.

use router_clock::ClockNow as _;
use std::{
    future::{Future, pending, ready},
    pin::Pin,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::DeliveryMessage;
use router_clock::ManualClock;
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    HandoffReceiptState, InboxDecision, InboxStore, MachineLocalStore, WakeHandoff,
};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use workspace_ids::{MessageId, SessionId};

use super::super::super::*;
use super::super::{sqlite_write_failure, test_inbox};
use super::{
    BASE_MS, GatePort, insert_wake, machine, session, wait_handoff, wake_msg, yield_turns,
};
use crate::{
    custody_run_group::CustodyStop,
    recipient_inbox::{InboxOfferResult, RecipientInbox},
    recipient_sessions::{
        DeliveryKind, RECIPIENT_LOOKUP_BUDGET, RecipientSessionAnswer, RecipientSessionDirectory,
        SavedDelivery, SavedDeliveryRead,
    },
};

struct LockCircleDirectory {
    session_store_lock: Arc<AsyncMutex<()>>,
    waiting_for_store_lock: StdMutex<Option<oneshot::Sender<()>>>,
    acquired_store_lock: StdMutex<Option<oneshot::Sender<()>>>,
}

impl RecipientSessionDirectory for LockCircleDirectory {
    fn saved_delivery<'a>(
        &'a self,
        _id: &'a SessionId,
        _kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(async move {
            if let Some(tx) = self
                .waiting_for_store_lock
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
            {
                let _ = tx.send(());
            }
            let _guard = self.session_store_lock.lock().await;
            if let Some(tx) = self
                .acquired_store_lock
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
            {
                let _ = tx.send(());
            }
            SavedDelivery::Unrestricted
        })
    }

    fn query_recipient_session<'lookup>(
        &'lookup self,
        _session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(ready(RecipientSessionAnswer::KnownOnce))
    }
}

struct LockCirclePort {
    clock: Arc<ManualClock>,
    msg_a: MessageId,
    session_store_lock: Arc<AsyncMutex<()>>,
    a_started: StdMutex<Option<oneshot::Sender<()>>>,
    release_a: StdMutex<Option<oneshot::Receiver<()>>>,
    b_acquired_lock: StdMutex<Option<oneshot::Sender<()>>>,
    release_b_lock: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl WakeDeliveryPort for LockCirclePort {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            if request.message_id == self.msg_a {
                if let Some(tx) = self.a_started.lock().ok().and_then(|mut s| s.take()) {
                    let _ = tx.send(());
                }
                let rx = self.release_a.lock().ok().and_then(|mut s| s.take());
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                return Ok(WakeHandoverOutcome::Accepted {
                    accepted_at: self.clock.utc_now(),
                });
            }
            let guard = self.session_store_lock.lock().await;
            if let Some(tx) = self.b_acquired_lock.lock().ok().and_then(|mut s| s.take()) {
                let _ = tx.send(());
            }
            let rx = self.release_b_lock.lock().ok().and_then(|mut s| s.take());
            if let Some(rx) = rx {
                let _ = rx.await;
            }
            drop(guard);
            Ok(WakeHandoverOutcome::Accepted {
                accepted_at: self.clock.utc_now(),
            })
        })
    }
}

#[tokio::test]
async fn a_shared_session_store_lock_never_deadlocks_between_handover_and_arriving_offer() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let session_store_lock = Arc::new(AsyncMutex::new(()));
    let (offer_waiting_tx, offer_waiting_rx) = oneshot::channel();
    let (offer_acquired_tx, mut offer_acquired_rx) = oneshot::channel();
    let directory = Arc::new(LockCircleDirectory {
        session_store_lock: session_store_lock.clone(),
        waiting_for_store_lock: StdMutex::new(Some(offer_waiting_tx)),
        acquired_store_lock: StdMutex::new(Some(offer_acquired_tx)),
    });
    let inbox: SharedRecipientInbox = Arc::new(AsyncMutex::new(RecipientInbox::new(
        store,
        machine(),
        directory,
        clock.clone(),
    )));

    let sess_a = session("sess-lock-a");
    let sess_b = session("sess-lock-b");
    let w_a = wake_msg(40, &sess_a, clock.utc_now());
    let w_b = wake_msg(41, &sess_b, clock.utc_now());
    insert_wake(&inbox, &w_a, BASE_MS).await;
    insert_wake(&inbox, &w_b, BASE_MS + 1).await;

    let (a_started_tx, a_started_rx) = oneshot::channel();
    let (release_a_tx, release_a_rx) = oneshot::channel();
    let (b_locked_tx, b_locked_rx) = oneshot::channel();
    let (release_b_tx, release_b_rx) = oneshot::channel();
    let port = Arc::new(LockCirclePort {
        clock: clock.clone(),
        msg_a: w_a.message_id.clone(),
        session_store_lock,
        a_started: StdMutex::new(Some(a_started_tx)),
        release_a: StdMutex::new(Some(release_a_rx)),
        b_acquired_lock: StdMutex::new(Some(b_locked_tx)),
        release_b_lock: StdMutex::new(Some(release_b_rx)),
    });

    let stop = CustodyStop::new();
    let runner =
        WakeHandoverRunner::new(Some(port), inbox.clone(), clock.clone(), stop.0.subscribe());
    let runner_task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    a_started_rx.await.unwrap();
    b_locked_rx.await.unwrap();

    let incoming_record = wake_msg(42, &session("sess-lock-c"), clock.utc_now());
    let incoming_offer =
        ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(incoming_record)), None)
            .unwrap();
    let first_offer = inbox
        .lock()
        .await
        .start_offer(incoming_offer, clock.utc_now())
        .unwrap();
    let offer_inbox = inbox.clone();
    let offer_task = tokio::spawn(async move {
        RecipientInbox::keep_shared_offer(&offer_inbox, first_offer, pending()).await
    });
    offer_waiting_rx.await.unwrap();
    clock
        .not_due_check_now(clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET))
        .await;

    release_a_tx.send(()).unwrap();
    yield_turns().await;
    release_b_tx.send(()).unwrap();
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }

    if offer_acquired_rx.try_recv().is_err() {
        clock.advance(RECIPIENT_LOOKUP_BUDGET).unwrap();
        let offer_result = offer_task.await.unwrap().unwrap();
        stop.request();
        runner_task.await.unwrap();
        panic!(
            "lock circle stalled offer until 10s RECIPIENT_LOOKUP_BUDGET elapsed: offer_result={offer_result:?}"
        );
    }

    let offer_result = offer_task.await.unwrap().unwrap();
    assert_eq!(
        offer_result,
        InboxOfferResult::Recorded {
            decision: InboxDecision::Accepted,
        }
    );
    assert_eq!(clock.now(), mark1, "clock must not move to clear the lock");
    wait_handoff(&inbox, &w_a.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;
    wait_handoff(&inbox, &w_b.message_id, |h| {
        matches!(h, WakeHandoff::Seen { .. })
    })
    .await;

    stop.request();
    runner_task.await.unwrap();
}

#[tokio::test]
async fn a_claim_that_saves_but_answers_with_an_error_reopens_and_is_offered_again() {
    for fail_after_write in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let clock =
            Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
        let store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine.sqlite"))
                .await
                .unwrap(),
        );
        let inbox = test_inbox(store, machine(), clock.clone());
        let sess = session("sess-claim-err");
        let w1 = wake_msg(50, &sess, clock.utc_now());
        let w2 = wake_msg(51, &sess, clock.utc_now());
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
            .claim_faults
            .push_back(if fail_after_write {
                ClaimFault::AfterWrite(err)
            } else {
                ClaimFault::BeforeWrite(err)
            });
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
        while errors.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        yield_turns().await;
        assert!(
            rx.try_recv().is_err(),
            "neither w1 nor w2 may run after a claim error"
        );
        if fail_after_write {
            wait_handoff(&inbox, &w1.message_id, |h| {
                matches!(h, WakeHandoff::Writing { .. })
            })
            .await;
        }

        // Next mark flushes the open reopen save first, restoring w1 (or no-op if unwritten),
        // then offers w1 followed immediately by w2 in arrival order.
        let mark2 = next_mark_after(mark1);
        clock.advance_to(mark2).unwrap();
        let first = rx.recv().await.unwrap();
        assert_eq!(first.request.message_id, w1.message_id);
        first
            .complete
            .send(Ok(WakeHandoverOutcome::Accepted {
                accepted_at: clock.utc_now(),
            }))
            .unwrap();
        let second = rx.recv().await.unwrap();
        assert_eq!(second.request.message_id, w2.message_id);
        second
            .complete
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
}

#[tokio::test]
async fn stop_at_every_point_of_a_line_leaves_the_exact_required_state() {
    // 1. Stop before claim -> stays Waiting, port never called.
    {
        let root = tempfile::tempdir().unwrap();
        let clock =
            Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
        let store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine.sqlite"))
                .await
                .unwrap(),
        );
        let inbox = test_inbox(store, machine(), clock.clone());
        let w = wake_msg(60, &session("sess-stop-1"), clock.utc_now());
        insert_wake(&inbox, &w, BASE_MS).await;

        let (tx, mut rx) = mpsc::unbounded_channel();
        let stop = CustodyStop::new();
        let runner = WakeHandoverRunner::new(
            Some(Arc::new(GatePort(tx))),
            inbox.clone(),
            clock.clone(),
            stop.0.subscribe(),
        );
        let (arrived_tx, arrived_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        runner.faults.lock().unwrap().before_claim = Some((arrived_tx, release_rx));
        let task = tokio::spawn(async move {
            runner
                .run(|error| panic!("unexpected error: {error}"))
                .await;
        });
        clock.advance_to(next_mark_after(clock.now())).unwrap();
        arrived_rx.await.unwrap();
        stop.request();
        release_tx.send(()).unwrap();
        task.await.unwrap();
        assert!(rx.try_recv().is_err());
        wait_handoff(&inbox, &w.message_id, |h| *h == WakeHandoff::Waiting).await;
    }

    // 2. Stop after claim, before port -> reopened to Waiting, port never called.
    {
        let root = tempfile::tempdir().unwrap();
        let clock =
            Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
        let store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine.sqlite"))
                .await
                .unwrap(),
        );
        let inbox = test_inbox(store, machine(), clock.clone());
        let w = wake_msg(61, &session("sess-stop-2"), clock.utc_now());
        insert_wake(&inbox, &w, BASE_MS).await;

        let (tx, mut rx) = mpsc::unbounded_channel();
        let stop = CustodyStop::new();
        let runner = WakeHandoverRunner::new(
            Some(Arc::new(GatePort(tx))),
            inbox.clone(),
            clock.clone(),
            stop.0.subscribe(),
        );
        let (arrived_tx, arrived_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        runner.faults.lock().unwrap().after_claim = Some((arrived_tx, release_rx));
        let task = tokio::spawn(async move {
            runner
                .run(|error| panic!("unexpected error: {error}"))
                .await;
        });
        clock.advance_to(next_mark_after(clock.now())).unwrap();
        arrived_rx.await.unwrap();
        stop.request();
        release_tx.send(()).unwrap();
        task.await.unwrap();
        assert!(rx.try_recv().is_err());
        wait_handoff(&inbox, &w.message_id, |h| *h == WakeHandoff::Waiting).await;
    }

    // 3. Stop at the port -> stays Writing, next start records NotKnown { receipt: Owed }.
    {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("machine.sqlite");
        let clock =
            Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
        let store = InboxStore::new(MachineLocalStore::open(&db).await.unwrap());
        let inbox = test_inbox(store, machine(), clock.clone());
        let w = wake_msg(62, &session("sess-stop-3"), clock.utc_now());
        insert_wake(&inbox, &w, BASE_MS).await;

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
        clock.advance_to(next_mark_after(clock.now())).unwrap();
        let held = rx.recv().await.unwrap();
        stop.request();
        task.await.unwrap();
        assert!(held.complete.is_closed());
        wait_handoff(&inbox, &w.message_id, |h| {
            matches!(h, WakeHandoff::Writing { .. })
        })
        .await;
        drop(inbox);

        let reopened = test_inbox(
            InboxStore::new(MachineLocalStore::open(&db).await.unwrap()),
            machine(),
            clock.clone(),
        );
        let stop2 = CustodyStop::new();
        let (tx2, _rx2) = mpsc::unbounded_channel();
        let runner2 = WakeHandoverRunner::new(
            Some(Arc::new(GatePort(tx2))),
            reopened.clone(),
            clock.clone(),
            stop2.0.subscribe(),
        );
        let task2 = tokio::spawn(async move {
            runner2
                .run(|error| panic!("unexpected error: {error}"))
                .await;
        });
        wait_handoff(&reopened, &w.message_id, |h| {
            *h == WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            }
        })
        .await;
        stop2.request();
        task2.await.unwrap();
    }

    // 4. Stop while saving -> finishes the save with retries (including REOPEN_RETRY_BACKOFF).
    {
        let root = tempfile::tempdir().unwrap();
        let clock =
            Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
        let store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine.sqlite"))
                .await
                .unwrap(),
        );
        let inbox = test_inbox(store, machine(), clock.clone());
        let w = wake_msg(63, &session("sess-stop-4"), clock.utc_now());
        insert_wake(&inbox, &w, BASE_MS).await;

        let (tx, mut rx) = mpsc::unbounded_channel();
        let stop = CustodyStop::new();
        let runner = WakeHandoverRunner::new(
            Some(Arc::new(GatePort(tx))),
            inbox.clone(),
            clock.clone(),
            stop.0.subscribe(),
        );
        let (arrived_tx, arrived_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let err = sqlite_write_failure(root.path()).await;
        {
            let mut faults = runner.faults.lock().unwrap();
            faults.before_save = Some((arrived_tx, release_rx));
            faults.save_faults.push_back(SaveFault::BeforeWrite(err));
        }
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
        let offered = rx.recv().await.unwrap();
        let accepted_at = clock.utc_now();
        offered
            .complete
            .send(Ok(WakeHandoverOutcome::Accepted { accepted_at }))
            .unwrap();
        arrived_rx.await.unwrap();
        stop.request();
        release_tx.send(()).unwrap();
        let backoff = clock.monotonic_now().after(REOPEN_RETRY_BACKOFF);
        clock.not_due_check_now(backoff).await;
        clock.advance(REOPEN_RETRY_BACKOFF).unwrap();
        task.await.unwrap();
        assert_eq!(errors.load(Ordering::Relaxed), 1);
        wait_handoff(&inbox, &w.message_id, |h| {
            *h == WakeHandoff::Seen {
                completed_at: accepted_at,
                receipt: HandoffReceiptState::Owed,
            }
        })
        .await;
    }
}

struct ClosingSessionPort {
    closed: Arc<AtomicBool>,
    first_id: MessageId,
    first_started: StdMutex<Option<oneshot::Sender<()>>>,
    release_first: StdMutex<Option<oneshot::Receiver<()>>>,
    clock: Arc<ManualClock>,
}

impl WakeDeliveryPort for ClosingSessionPort {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            if request.message_id == self.first_id {
                if let Some(tx) = self.first_started.lock().ok().and_then(|mut s| s.take()) {
                    let _ = tx.send(());
                }
                let rx = self.release_first.lock().ok().and_then(|mut s| s.take());
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                return Ok(WakeHandoverOutcome::Accepted {
                    accepted_at: self.clock.utc_now(),
                });
            }
            if self.closed.load(Ordering::Acquire) {
                return Ok(WakeHandoverOutcome::Refused(MessageRefusal::SessionClosed));
            }
            Ok(WakeHandoverOutcome::Accepted {
                accepted_at: self.clock.utc_now(),
            })
        })
    }
}

#[tokio::test]
async fn a_session_closed_while_its_wakes_stand_in_line_refuses_the_rest_as_session_closed() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let inbox = test_inbox(store, machine(), clock.clone());
    let sess = session("sess-closing");
    let w1 = wake_msg(70, &sess, clock.utc_now());
    let w2 = wake_msg(71, &sess, clock.utc_now());
    let w3 = wake_msg(72, &sess, clock.utc_now());
    insert_wake(&inbox, &w1, BASE_MS).await;
    insert_wake(&inbox, &w2, BASE_MS + 1).await;
    insert_wake(&inbox, &w3, BASE_MS + 2).await;

    let closed = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let port = Arc::new(ClosingSessionPort {
        closed: closed.clone(),
        first_id: w1.message_id.clone(),
        first_started: StdMutex::new(Some(started_tx)),
        release_first: StdMutex::new(Some(release_rx)),
        clock: clock.clone(),
    });

    let stop = CustodyStop::new();
    let runner =
        WakeHandoverRunner::new(Some(port), inbox.clone(), clock.clone(), stop.0.subscribe());
    let task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected error: {error}"))
            .await;
    });

    let mark1 = next_mark_after(clock.now());
    clock.advance_to(mark1).unwrap();
    started_rx.await.unwrap();
    // Close the session while w1 is in flight and w2, w3 stand in line.
    closed.store(true, Ordering::Release);
    release_tx.send(()).unwrap();

    wait_handoff(&inbox, &w1.message_id, |h| {
        matches!(
            h,
            WakeHandoff::Seen {
                receipt: HandoffReceiptState::Owed,
                ..
            }
        )
    })
    .await;
    for trailing in [&w2, &w3] {
        wait_handoff(&inbox, &trailing.message_id, |h| {
            *h == WakeHandoff::Refused {
                reason: MessageRefusal::SessionClosed,
                receipt: HandoffReceiptState::Owed,
            }
        })
        .await;
    }
    assert_eq!(clock.now(), mark1);

    stop.request();
    task.await.unwrap();
}
