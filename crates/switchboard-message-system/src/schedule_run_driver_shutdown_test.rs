#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use central_link_protocol::schedule_rpc::{ScheduleRunOutcome, StartScheduleRun};
use futures_util::future::BoxFuture;
use router_clock::ManualClock;
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, PendingScheduleAttempt, PendingScheduleCursor, PendingSchedulePage,
    ScheduleAttemptStore, ScheduleAttemptStoreError, ScheduleOutcomeWrite,
};
use tokio::sync::{Mutex, Notify, mpsc, oneshot, watch};

use super::*;
use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};

struct ChannelCalls(mpsc::UnboundedReceiver<ReceivedCall>);

impl MacCallSource for ChannelCalls {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>> {
        Box::pin(self.0.recv())
    }
}

struct DiscardDelivery;
impl OutboundDelivery for DiscardDelivery {
    fn deliver(&self, _outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool> {
        Box::pin(std::future::ready(false))
    }
}

struct FinishImmediately;
impl ScheduleRunExecutionPort for FinishImmediately {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            reporter
                .report(ScheduleRunOutcome::TurnAccepted {
                    accepted_at: start.due_at,
                })
                .await;
            reporter.report(ScheduleRunOutcome::TurnFinished {}).await;
        })
    }
}

fn target() -> ScheduleRunTarget {
    ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    }
}

#[tokio::test]
async fn shutdown_drains_persist_worker_in_retry_backoff() {
    struct FailFirstFinishStore {
        inner: Arc<Mutex<ScheduleAttemptStore>>,
        fail_finish: AtomicBool,
        failed_once: Notify,
    }

    impl ScheduleAttemptStorePort for FailFirstFinishStore {
        fn admit<'call>(
            &'call self,
            start: &'call StartScheduleRun,
            available: bool,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
            self.inner.admit(start, available, now)
        }
        fn record<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
            outcome: &'call ScheduleRunOutcome,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
            Box::pin(async move {
                if matches!(outcome, ScheduleRunOutcome::TurnFinished {})
                    && self.fail_finish.swap(false, Ordering::SeqCst)
                {
                    self.failed_once.notify_one();
                    return Err(ScheduleAttemptStoreError::Corrupt);
                }
                self.inner.record(run_id, attempt, outcome, now).await
            })
        }
        fn mark_acknowledged<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
            count: usize,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
            self.inner.mark_acknowledged(run_id, attempt, count, now)
        }
        fn pending_for<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
        ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>>
        {
            self.inner.pending_for(run_id, attempt)
        }
        fn unacknowledged<'call>(
            &'call self,
            limit: usize,
            after: Option<&'call PendingScheduleCursor>,
        ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
            self.inner.unacknowledged(limit, after)
        }
        fn prune<'call>(
            &'call self,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<u64, ScheduleAttemptStoreError>> {
            self.inner.prune(now)
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(401);
    let clock = Arc::new(ManualClock::new(start.due_at));
    let raw_store = Arc::new(Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()));
    let store = Arc::new(FailFirstFinishStore {
        inner: raw_store,
        fail_finish: AtomicBool::new(true),
        failed_once: Notify::new(),
    });
    let (calls_tx, calls_rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let this_mac = target();

    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac.clone(),
        Arc::new(FinishImmediately),
        clock.clone(),
        store.clone(),
        stop_rx,
        |_, _| Arc::new(DiscardDelivery),
    ));

    let (reply_tx, reply_rx) = oneshot::channel();
    let envelope = start_schedule_run_envelope(this_mac.organization_id.clone(), start.clone());
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(envelope)),
            reply: Box::new(move |res| {
                let _ = reply_tx.send(res);
            }),
        })
        .unwrap();
    assert!(reply_rx.await.unwrap().is_ok());

    // Wait until TurnFinished fails its first write and enters retry backoff (ManualClock is NOT
    // advanced, so persist_outcomes is asleep in PERSIST_BACKOFF and has NOT emitted Unpersisted).
    store.failed_once.notified().await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }

    // Trigger graceful stop while persist_outcomes is sleeping in backoff; SQLite is now writable.
    stop_tx.send_replace(true);
    loop_task.await.unwrap();

    let mut reopened = ScheduleAttemptStore::open(&path).await.unwrap();
    let pending = reopened
        .pending_for(&start.run_id, start.attempt)
        .await
        .unwrap()
        .expect("attempt must survive graceful stop from retry backoff");
    assert_eq!(
        pending.outcomes,
        vec![
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: start.due_at
            },
            ScheduleRunOutcome::TurnFinished {}
        ]
    );
}

#[tokio::test]
async fn periodic_flush_does_not_block_new_start_intake() {
    struct BlockFallbackFlushStore {
        inner: Arc<Mutex<ScheduleAttemptStore>>,
        first_run: ScheduleRunId,
        fail_initial_retries: AtomicBool,
        block_on_flush: AtomicBool,
        entered_flush: Notify,
        release_flush: Notify,
    }

    impl ScheduleAttemptStorePort for BlockFallbackFlushStore {
        fn admit<'call>(
            &'call self,
            start: &'call StartScheduleRun,
            available: bool,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
            self.inner.admit(start, available, now)
        }
        fn record<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
            outcome: &'call ScheduleRunOutcome,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
            Box::pin(async move {
                if *run_id == self.first_run
                    && matches!(outcome, ScheduleRunOutcome::TurnFinished {})
                {
                    if self.fail_initial_retries.load(Ordering::SeqCst) {
                        return Err(ScheduleAttemptStoreError::Corrupt);
                    }
                    if self.block_on_flush.swap(false, Ordering::SeqCst) {
                        self.entered_flush.notify_one();
                        self.release_flush.notified().await;
                    }
                }
                self.inner.record(run_id, attempt, outcome, now).await
            })
        }
        fn mark_acknowledged<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
            count: usize,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
            self.inner.mark_acknowledged(run_id, attempt, count, now)
        }
        fn pending_for<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
        ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>>
        {
            self.inner.pending_for(run_id, attempt)
        }
        fn unacknowledged<'call>(
            &'call self,
            limit: usize,
            after: Option<&'call PendingScheduleCursor>,
        ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
            self.inner.unacknowledged(limit, after)
        }
        fn prune<'call>(
            &'call self,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<u64, ScheduleAttemptStoreError>> {
            self.inner.prune(now)
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let first = scheduled_start(402);
    let second = scheduled_start(403);
    let clock = Arc::new(ManualClock::new(first.due_at));
    let raw_store = Arc::new(Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()));
    let store = Arc::new(BlockFallbackFlushStore {
        inner: raw_store,
        first_run: first.run_id.clone(),
        fail_initial_retries: AtomicBool::new(true),
        block_on_flush: AtomicBool::new(true),
        entered_flush: Notify::new(),
        release_flush: Notify::new(),
    });
    let (calls_tx, calls_rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let this_mac = target();

    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac.clone(),
        Arc::new(FinishImmediately),
        clock.clone(),
        store.clone(),
        stop_rx,
        |_, _| Arc::new(DiscardDelivery),
    ));

    // Send first start so its TurnFinished exhausts initial retries and enters fallback_outcomes.
    let (reply1_tx, reply1_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                first.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = reply1_tx.send(res);
            }),
        })
        .unwrap();
    assert!(reply1_rx.await.unwrap().is_ok());

    // Advance past the 4 persist retries (4 * 1s) so TurnFinished moves into fallback_outcomes.
    for _ in 0..5 {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        clock.advance(Duration::from_secs(1)).unwrap();
    }
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    // Now allow flush to block inside store.record() and trigger the 5s resume tick.
    store.fail_initial_retries.store(false, Ordering::SeqCst);
    clock.advance(REPORT_RESUME_BACKOFF).unwrap();
    store.entered_flush.notified().await;

    // While periodic fallback flush is blocked inside store.record(), a fresh StartScheduleRun
    // must STILL be admitted and answered immediately without waiting for the flush!
    let (reply2_tx, reply2_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                second.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = reply2_tx.send(res);
            }),
        })
        .unwrap();
    assert!(
        reply2_rx.await.unwrap().is_ok(),
        "fresh StartScheduleRun intake must reply even while periodic fallback flush is blocked"
    );

    // Unblock the flush and stop cleanly.
    store.release_flush.notify_one();
    stop_tx.send_replace(true);
    loop_task.await.unwrap();
}

#[tokio::test]
async fn bounded_attempt_store_bounds_admit_under_mutex_contention() {
    use crate::schedule_attempt_book::{ADMIT_LOCK_BUDGET, BoundedAttemptStore};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let contended = scheduled_start(404);
    let later = scheduled_start(405);
    let clock = Arc::new(ManualClock::new(contended.due_at));
    let raw_store = ScheduleAttemptStore::open(&path).await.unwrap();
    let bounded = Arc::new(BoundedAttemptStore::new(raw_store, clock.clone()));
    let (calls_tx, calls_rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let this_mac = target();

    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac.clone(),
        Arc::new(FinishImmediately),
        clock.clone(),
        bounded.clone(),
        stop_rx,
        |_, _| Arc::new(DiscardDelivery),
    ));

    // Let t=0 initial ticks settle, then hold the production store mutex directly (reproducing
    // contention from background SQLite writes / resume scans).
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    let guard = bounded.store_mutex().lock().await;

    // Trigger periodic resume scan while the mutex is held: intake must NOT stall behind it.
    clock.advance(REPORT_RESUME_BACKOFF).unwrap();
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }

    // Send a fresh StartScheduleRun while the production mutex is held.
    let (reply_tx, reply_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                contended.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = reply_tx.send(res);
            }),
        })
        .unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    // Advancing only ADMIT_LOCK_BUDGET (2s < 5s Central reply deadline) must reply CapacityFull
    // without touching SQLite or letting admission slip past Central's deadline.
    clock.advance(ADMIT_LOCK_BUDGET).unwrap();
    let reply = reply_rx.await.unwrap().expect("bounded reply");
    let MacCallReply::StartScheduleRun(receipt) = reply else {
        panic!("expected StartScheduleRun reply");
    };
    assert_eq!(
        receipt.body.admission,
        StartScheduleRunAdmission::CapacityFull
    );

    // Release the production mutex: no partial claim exists for `contended`, and a fresh start admits.
    drop(guard);
    let (reply2_tx, reply2_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                later.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = reply2_tx.send(res);
            }),
        })
        .unwrap();
    let reply2 = reply2_rx.await.unwrap().expect("uncontended reply");
    let MacCallReply::StartScheduleRun(receipt2) = reply2 else {
        panic!("expected StartScheduleRun reply");
    };
    assert_eq!(receipt2.body.admission, StartScheduleRunAdmission::Accepted);

    stop_tx.send_replace(true);
    loop_task.await.unwrap();

    let mut reopened = ScheduleAttemptStore::open(&path).await.unwrap();
    assert!(
        reopened
            .pending_for(&contended.run_id, contended.attempt)
            .await
            .unwrap()
            .is_none(),
        "CapacityFull admission timeout must never leave a committed SQLite claim"
    );
}
