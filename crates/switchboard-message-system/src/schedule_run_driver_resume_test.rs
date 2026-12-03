#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use central_link_protocol::schedule_rpc::start_schedule_run_envelope;
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, PendingScheduleCursor, PendingSchedulePage, ScheduleAttemptClaim,
    ScheduleAttemptStore,
};
use tokio::sync::oneshot;

struct ChannelCalls(mpsc::Receiver<ReceivedCall>);

impl MacCallSource for ChannelCalls {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>> {
        Box::pin(self.0.recv())
    }
}

fn call_pair(
    request: MacCall,
) -> (
    ReceivedCall,
    oneshot::Receiver<Result<MacCallReply, LinkCallRefusal>>,
) {
    let (tx, rx) = oneshot::channel();
    (
        ReceivedCall {
            request: Box::new(request),
            reply: Box::new(move |outcome| {
                let _ = tx.send(outcome);
            }),
        },
        rx,
    )
}

#[tokio::test]
async fn restart_resumes_unacknowledged_terminal_outcome_without_start_reoffer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(41);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    {
        let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
        let claimed = store
            .admit_and_claim(&start.run_id, start.attempt, start.due_at)
            .await
            .unwrap();
        assert_eq!(claimed, ScheduleAttemptClaim::Execute);
        let accepted = ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at,
        };
        store
            .record_outcome(&start.run_id, start.attempt, &accepted, start.due_at)
            .await
            .unwrap();
        store
            .mark_acknowledged(&start.run_id, start.attempt, 1, start.due_at)
            .await
            .unwrap();
        let finished = ScheduleRunOutcome::TurnFinished {};
        store
            .record_outcome(&start.run_id, start.attempt, &finished, start.due_at)
            .await
            .unwrap();
        store.close().await.unwrap();
    }
    let executor = executor();
    let mut reopened = reopened_driver(&path, executor.clone(), clock.clone()).await;
    let (outbound, mut received) = wire(None);
    let make_reporter = |_, _| outbound.clone() as Arc<dyn OutboundDelivery>;
    reopened.resume_unacknowledged(&make_reporter).await;
    let (completed, progressed) = reopened.report_tasks.join_next().await.unwrap().unwrap();
    assert!(progressed);
    assert_eq!(completed, (start.run_id.clone(), start.attempt));
    reopened.finish_report_task(&completed);
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnFinished {}
    );
    assert!(received.try_recv().is_err());
    assert!(
        reopened
            .attempt_store
            .unacknowledged(10, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        executor
            .invocations
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[tokio::test]
async fn failing_first_page_does_not_starve_thirty_third_healthy_report() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let base: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(base));
    let mut ids = Vec::new();
    {
        let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
        for ordinal in 1_u16..=33 {
            let start = scheduled_start(ordinal);
            let at = base + chrono::TimeDelta::seconds(i64::from(ordinal));
            store
                .admit_and_claim(&start.run_id, start.attempt, at)
                .await
                .unwrap();
            let accepted = ScheduleRunOutcome::TurnAccepted { accepted_at: at };
            store
                .record_outcome(&start.run_id, start.attempt, &accepted, at)
                .await
                .unwrap();
            ids.push(start.run_id);
        }
        store.close().await.unwrap();
    }
    let healthy_id = ids[32].clone();
    let (delivered_tx, mut delivered_rx) = mpsc::unbounded_channel();
    let make_reporter = move |run_id: ScheduleRunId, _| -> Arc<dyn OutboundDelivery> {
        let succeed = run_id == healthy_id;
        Arc::new(Wire {
            arrived: delivered_tx.clone(),
            hold_acceptance: tokio::sync::Mutex::new(None),
            acknowledge: succeed,
        })
    };
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;
    // Pass 1: oldest 32 fail transiently; cursor advances past row 32.
    driver.resume_unacknowledged(&make_reporter).await;
    while let Some(joined) = driver.report_tasks.join_next().await {
        let (key, progressed) = joined.unwrap();
        assert!(!progressed);
        driver.finish_report_task(&key);
    }
    assert!(driver.resume_cursor.is_some());
    // Pass 2: reaches healthy row 33 immediately and acknowledges it.
    driver.resume_unacknowledged(&make_reporter).await;
    let (joined, progressed) = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(progressed);
    assert_eq!(joined.0, ids[32]);
    driver.finish_report_task(&joined);
    let mut total = 0;
    while delivered_rx.try_recv().is_ok() {
        total += 1;
    }
    assert_eq!(total, 33);
    // Row 33 is now acknowledged; only the 32 failing rows remain pending.
    let remaining = driver
        .attempt_store
        .unacknowledged(64, None)
        .await
        .unwrap()
        .items;
    assert_eq!(remaining.len(), 32);
    assert!(remaining.iter().all(|item| item.run_id != ids[32]));
}

#[tokio::test]
async fn saturated_report_tasks_immediately_refuse_unclaimed_starts_with_capacity_full() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let claimed = scheduled_start(50);
    let clock = Arc::new(router_clock::ManualClock::new(claimed.due_at));
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;
    assert!(matches!(
        driver.admit(&claimed).await.unwrap(),
        StartAdmission::Execute
    ));
    for ordinal in 0..MAX_REPORT_TASKS {
        let pending = scheduled_start(100 + u16::try_from(ordinal).unwrap());
        let key = (pending.run_id, pending.attempt);
        driver.active_reports.insert(key.clone());
        driver.report_tasks.spawn(async move {
            std::future::pending::<()>().await;
            (key, false)
        });
    }
    let unclaimed = scheduled_start(51);
    assert!(matches!(
        driver.admit(&unclaimed).await.unwrap(),
        StartAdmission::Full
    ));
    assert!(matches!(
        driver.admit(&claimed).await.unwrap(),
        StartAdmission::Replay(_)
    ));
}

struct MutexHeldStore {
    inner: tokio::sync::Mutex<ScheduleAttemptStore>,
    entered_record: tokio::sync::Mutex<Option<oneshot::Sender<()>>>,
    release_record: tokio::sync::Mutex<Option<oneshot::Receiver<()>>>,
}

impl ScheduleAttemptStorePort for MutexHeldStore {
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        available: bool,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let mut store = self.inner.lock().await;
            if !available {
                return Ok(match store.replay(&start.run_id, start.attempt).await? {
                    Some(outcomes) => StartAdmission::Replay(outcomes),
                    None => StartAdmission::Full,
                });
            }
            Ok(
                match store
                    .admit_and_claim(&start.run_id, start.attempt, now)
                    .await?
                {
                    ScheduleAttemptClaim::Execute => StartAdmission::Execute,
                    ScheduleAttemptClaim::Replay(outcomes) => StartAdmission::Replay(outcomes),
                },
            )
        })
    }

    fn record<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            // Hold the real store mutex across a yield to prove the outer loop never deadlocks.
            let mut store = self.inner.lock().await;
            if let Some(entered) = self.entered_record.lock().await.take() {
                let _ = entered.send(());
            }
            if let Some(gate) = self.release_record.lock().await.take() {
                let _ = gate.await;
            }
            store
                .record_outcome(&start.run_id, start.attempt, outcome, now)
                .await
        })
    }

    fn mark_acknowledged<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.inner
                .lock()
                .await
                .mark_acknowledged(run_id, attempt, count, now)
                .await
        })
    }

    fn unacknowledged<'call>(
        &'call self,
        limit: usize,
        after: Option<&'call PendingScheduleCursor>,
    ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.inner.lock().await.unacknowledged(limit, after).await })
    }

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.inner.lock().await.prune(now).await })
    }
}

#[tokio::test]
async fn run_schedule_calls_never_deadlocks_when_report_task_holds_store_mutex() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let first = scheduled_start(71);
    let second = scheduled_start(72);
    let clock = Arc::new(router_clock::ManualClock::new(first.due_at));
    let this_mac = ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    };
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let store = Arc::new(MutexHeldStore {
        inner: tokio::sync::Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()),
        entered_record: tokio::sync::Mutex::new(Some(entered_tx)),
        release_record: tokio::sync::Mutex::new(Some(release_rx)),
    });
    let (calls_tx, calls_rx) = mpsc::channel(4);
    let (stop_tx, stop_rx) = watch::channel(false);
    let (outbound, mut received) = wire(None);
    let make_reporter = move |_, _| outbound.clone() as Arc<dyn OutboundDelivery>;
    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac.clone(),
        executor(),
        clock.clone(),
        store,
        stop_rx,
        make_reporter,
    ));

    let (call1, answer1) = call_pair(MacCall::StartScheduleRun(start_schedule_run_envelope(
        this_mac.organization_id.clone(),
        first.clone(),
    )));
    calls_tx.send(call1).await.unwrap();
    assert!(matches!(answer1.await, Ok(Ok(_))));
    // Wait until the spawned report task holds the store mutex inside record().
    entered_rx.await.unwrap();

    // Send a second start while the report task holds the mutex; outer loop awaits the mutex.
    let (call2, answer2) = call_pair(MacCall::StartScheduleRun(start_schedule_run_envelope(
        this_mac.organization_id.clone(),
        second.clone(),
    )));
    calls_tx.send(call2).await.unwrap();
    tokio::task::yield_now().await;

    // Release the report task's SQLite step; independently polled JoinSet task wakes the loop!
    release_tx.send(()).unwrap();
    assert!(matches!(answer2.await, Ok(Ok(_))));
    for _ in 0..4 {
        assert!(received.recv().await.is_some());
    }
    stop_tx.send_replace(true);
    loop_task.await.unwrap();
}

#[tokio::test]
async fn slow_sqlite_write_does_not_hide_an_on_time_completion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(61);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let (release_sqlite, held_sqlite) = oneshot::channel();
    let slow_store = Arc::new(MutexHeldStore {
        inner: tokio::sync::Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()),
        entered_record: tokio::sync::Mutex::new(None),
        release_record: tokio::sync::Mutex::new(Some(held_sqlite)),
    });
    let mut driver = AttemptDriver::new(executor(), clock.clone(), slow_store);
    let admission = driver.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Execute));
    let (outbound, mut received) = wire(None);
    let key = (start.run_id.clone(), start.attempt);
    driver.dispatch(start.clone(), admission, outbound);

    let (observed_done, observed_wait) = oneshot::channel();
    tokio::join!(
        async {
            assert!(driver.jobs.join_next().await.unwrap().is_ok());
            observed_done.send(()).unwrap();
        },
        async {
            assert_eq!(
                driver.report_tasks.join_next().await.unwrap().unwrap().0,
                key
            );
        },
        async {
            observed_wait.await.unwrap();
            clock.advance(Duration::from_secs(2)).unwrap();
            release_sqlite.send(()).unwrap();
            assert_eq!(
                received.recv().await,
                Some(ScheduleRunOutcome::TurnAccepted {
                    accepted_at: start.due_at
                })
            );
            assert_eq!(
                received.recv().await,
                Some(ScheduleRunOutcome::TurnFinished {})
            );
        }
    );
}

#[tokio::test]
async fn partial_capacity_advances_resume_cursor_only_through_queued_rows() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let base: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(base));
    let mut ids = Vec::new();
    {
        let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
        for ordinal in 1_u16..=3 {
            let start = scheduled_start(ordinal);
            let at = base + chrono::TimeDelta::seconds(i64::from(ordinal));
            store
                .admit_and_claim(&start.run_id, start.attempt, at)
                .await
                .unwrap();
            let accepted = ScheduleRunOutcome::TurnAccepted { accepted_at: at };
            store
                .record_outcome(&start.run_id, start.attempt, &accepted, at)
                .await
                .unwrap();
            ids.push(start.run_id);
        }
        store.close().await.unwrap();
    }
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;
    // Occupy MAX_REPORT_TASKS - 1 slots so only 1 slot is free for resume_unacknowledged.
    for ordinal in 0..(MAX_REPORT_TASKS - 1) {
        let busy = scheduled_start(200 + u16::try_from(ordinal).unwrap());
        let key = (busy.run_id, busy.attempt);
        driver.active_reports.insert(key.clone());
        driver.report_tasks.spawn(async move {
            std::future::pending::<()>().await;
            (key, false)
        });
    }
    let (tx, _rx) = mpsc::unbounded_channel();
    let make_reporter = move |_, _| -> Arc<dyn OutboundDelivery> {
        Arc::new(Wire {
            arrived: tx.clone(),
            hold_acceptance: tokio::sync::Mutex::new(None),
            acknowledge: false,
        })
    };
    // Pass 1 queues ONLY row 1 and keeps cursor at row 1 (does NOT skip rows 2 and 3).
    driver.resume_unacknowledged(&make_reporter).await;
    assert_eq!(
        driver.resume_cursor.as_ref().map(|c| c.run_id.as_str()),
        Some(ids[0].as_str())
    );
    let (key1, _) = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(key1.0, ids[0]);
    driver.finish_report_task(&key1);

    // Pass 2 with 1 free slot reaches row 2 next (never wraps prematurely past row 2/3).
    driver.resume_unacknowledged(&make_reporter).await;
    assert_eq!(
        driver.resume_cursor.as_ref().map(|c| c.run_id.as_str()),
        Some(ids[1].as_str())
    );
    let (key2, _) = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(key2.0, ids[1]);
    driver.finish_report_task(&key2);

    // Pass 3 reaches row 3 cleanly.
    driver.resume_unacknowledged(&make_reporter).await;
    let (key3, _) = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(key3.0, ids[2]);
}

#[tokio::test]
async fn deferred_report_waits_for_paced_backoff_instead_of_tight_looping() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(81);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    {
        let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
        store
            .admit_and_claim(&start.run_id, start.attempt, start.due_at)
            .await
            .unwrap();
        let accepted = ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at,
        };
        store
            .record_outcome(&start.run_id, start.attempt, &accepted, start.due_at)
            .await
            .unwrap();
        store.close().await.unwrap();
    }
    let this_mac = ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    };
    let store = Arc::new(tokio::sync::Mutex::new(
        ScheduleAttemptStore::open(&path).await.unwrap(),
    ));
    let (_calls_tx, calls_rx) = mpsc::channel(2);
    let (stop_tx, stop_rx) = watch::channel(false);
    let (attempts_tx, mut attempts_rx) = mpsc::unbounded_channel();
    let make_reporter = move |_, _| -> Arc<dyn OutboundDelivery> {
        Arc::new(Wire {
            arrived: attempts_tx.clone(),
            hold_acceptance: tokio::sync::Mutex::new(None),
            // Defer (not settled) on every delivery attempt.
            acknowledge: false,
        })
    };
    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac,
        executor(),
        clock.clone(),
        store,
        stop_rx,
        make_reporter,
    ));

    // Initial startup sweep attempts delivery once, gets Defer, and then rests.
    assert!(attempts_rx.recv().await.is_some());
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        attempts_rx.try_recv().is_err(),
        "deferred report must NOT tight-loop before REPORT_RESUME_BACKOFF"
    );

    // Advancing past the 5-second backoff triggers exactly one paced retry.
    clock.advance(REPORT_RESUME_BACKOFF).unwrap();
    assert!(attempts_rx.recv().await.is_some());
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(attempts_rx.try_recv().is_err());

    stop_tx.send_replace(true);
    loop_task.await.unwrap();
}
