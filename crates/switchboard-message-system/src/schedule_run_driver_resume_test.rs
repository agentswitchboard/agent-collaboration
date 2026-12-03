#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use central_link_protocol::schedule_rpc::start_schedule_run_envelope;
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, PendingScheduleAttempt, PendingScheduleCursor, PendingSchedulePage,
    ScheduleAttemptClaim, ScheduleAttemptStore,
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
    let rep = fixed_reporter(outbound);
    reopened.resume_unacknowledged(&rep).await;
    let done = reopened.report_tasks.join_next().await.unwrap().unwrap();
    assert!(done.progressed);
    assert_eq!(done.key, (start.run_id.clone(), start.attempt));
    reopened.finish_report_task(done, &rep);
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
    driver.resume_unacknowledged(&make_reporter).await;
    while let Some(joined) = driver.report_tasks.join_next().await {
        let done = joined.unwrap();
        assert!(!done.progressed);
        driver.finish_report_task(done, &make_reporter);
    }
    assert!(driver.resume_cursor.is_some());
    driver.resume_unacknowledged(&make_reporter).await;
    let done = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(done.progressed);
    assert_eq!(done.key.0, ids[32]);
    driver.finish_report_task(done, &make_reporter);
    let mut total = 0;
    while delivered_rx.try_recv().is_ok() {
        total += 1;
    }
    assert_eq!(total, 33);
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
            ReportTaskDone {
                key,
                progressed: false,
                drained_fallback: 0,
            }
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
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let mut store = self.inner.lock().await;
            if let Some(entered) = self.entered_record.lock().await.take() {
                let _ = entered.send(());
            }
            if let Some(gate) = self.release_record.lock().await.take() {
                let _ = gate.await;
            }
            store.record_outcome(run_id, attempt, outcome, now).await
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

    fn pending_for<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
    ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>> {
        Box::pin(async move { self.inner.lock().await.pending_for(run_id, attempt).await })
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
    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac.clone(),
        executor(),
        clock.clone(),
        store,
        stop_rx,
        fixed_reporter(outbound),
    ));

    let (call1, answer1) = call_pair(MacCall::StartScheduleRun(start_schedule_run_envelope(
        this_mac.organization_id.clone(),
        first.clone(),
    )));
    calls_tx.send(call1).await.unwrap();
    assert!(matches!(answer1.await, Ok(Ok(_))));
    entered_rx.await.unwrap();

    let (call2, answer2) = call_pair(MacCall::StartScheduleRun(start_schedule_run_envelope(
        this_mac.organization_id.clone(),
        second.clone(),
    )));
    calls_tx.send(call2).await.unwrap();
    tokio::task::yield_now().await;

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
    let rep = fixed_reporter(outbound);
    driver.dispatch(start.clone(), admission, &rep);

    let (observed_done, observed_wait) = oneshot::channel();
    let mut observed_done = Some(observed_done);
    let drive = async {
        while !driver.jobs.is_empty()
            || !driver.persist_tasks.is_empty()
            || !driver.report_tasks.is_empty()
        {
            tokio::select! {
                Some(_) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {
                    if let Some(tx) = observed_done.take() {
                        let _ = tx.send(());
                    }
                }
                Some(_) = driver.persist_tasks.join_next(), if !driver.persist_tasks.is_empty() => {}
                Some(notice) = driver.persist_events_rx.recv() => {
                    driver.handle_persist_notice(notice, &rep);
                }
                Some(done) = driver.report_tasks.join_next(), if !driver.report_tasks.is_empty() => {
                    driver.finish_report_task(done.unwrap(), &rep);
                }
            }
        }
    };
    tokio::join!(drive, async {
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
    });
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
    for ordinal in 0..(MAX_REPORT_TASKS - 1) {
        let busy = scheduled_start(200 + u16::try_from(ordinal).unwrap());
        let key = (busy.run_id, busy.attempt);
        driver.active_reports.insert(key.clone());
        driver.report_tasks.spawn(async move {
            std::future::pending::<()>().await;
            ReportTaskDone {
                key,
                progressed: false,
                drained_fallback: 0,
            }
        });
    }
    let (tx, _rx) = mpsc::unbounded_channel();
    let rep = fixed_reporter(Arc::new(Wire {
        arrived: tx,
        hold_acceptance: tokio::sync::Mutex::new(None),
        acknowledge: false,
    }));
    driver.resume_unacknowledged(&rep).await;
    let first_cursor = driver.resume_cursor.expect("cursor after row 1");
    let done1 = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done1.key.0, ids[0]);
    driver.finish_report_task(done1, &rep);

    driver.resume_unacknowledged(&rep).await;
    let second_cursor = driver.resume_cursor.expect("cursor after row 2");
    assert!(second_cursor.row_id > first_cursor.row_id);
    let done2 = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done2.key.0, ids[1]);
    driver.finish_report_task(done2, &rep);

    driver.resume_unacknowledged(&rep).await;
    let done3 = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done3.key.0, ids[2]);
}

async fn seed_accepted(path: &std::path::Path, start: &StartScheduleRun, at: Timestamp) {
    let mut store = ScheduleAttemptStore::open(path).await.unwrap();
    store
        .admit_and_claim(&start.run_id, start.attempt, at)
        .await
        .unwrap();
    let accepted = ScheduleRunOutcome::TurnAccepted { accepted_at: at };
    store
        .record_outcome(&start.run_id, start.attempt, &accepted, at)
        .await
        .unwrap();
    store.close().await.unwrap();
}

#[tokio::test]
async fn deferred_report_waits_for_paced_backoff_instead_of_tight_looping() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(81);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    seed_accepted(&path, &start, start.due_at).await;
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
    let rep = fixed_reporter(Arc::new(Wire {
        arrived: attempts_tx,
        hold_acceptance: tokio::sync::Mutex::new(None),
        acknowledge: false,
    }));
    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        ChannelCalls(calls_rx),
        this_mac,
        executor(),
        clock.clone(),
        store,
        stop_rx,
        rep,
    ));

    assert!(attempts_rx.recv().await.is_some());
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        attempts_rx.try_recv().is_err(),
        "deferred report must NOT tight-loop before REPORT_RESUME_BACKOFF"
    );

    clock.advance(REPORT_RESUME_BACKOFF).unwrap();
    assert!(attempts_rx.recv().await.is_some());
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(attempts_rx.try_recv().is_err());

    stop_tx.send_replace(true);
    loop_task.await.unwrap();
}

#[tokio::test]
async fn fallback_completion_never_drops_or_overtakes_held_acceptance() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(94);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    seed_accepted(&path, &start, start.due_at).await;
    let key = (start.run_id.clone(), start.attempt);
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;

    // Step 1: TurnAccepted delivery is held in flight during an outage (will fail / return false).
    let (release_outage, held_outage) = oneshot::channel();
    let (outage_tx, mut outage_rx) = mpsc::unbounded_channel();
    let outage_rep = fixed_reporter(Arc::new(Wire {
        arrived: outage_tx,
        hold_acceptance: tokio::sync::Mutex::new(Some(held_outage)),
        acknowledge: false,
    }));
    driver.handle_persist_notice(PersistNotice::Persisted(key.clone()), &outage_rep);
    assert_eq!(
        outage_rx.recv().await,
        Some(ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at
        })
    );

    // Step 2: While TurnAccepted is held and unacknowledged, TurnFinished fails SQLite persistence
    // and arrives as Unpersisted. It MUST NOT overtake TurnAccepted and MUST NOT be dropped!
    driver.handle_persist_notice(
        PersistNotice::Unpersisted {
            key: key.clone(),
            outcome: ScheduleRunOutcome::TurnFinished {},
        },
        &outage_rep,
    );
    assert!(
        outage_rx.try_recv().is_err(),
        "TurnFinished must never be sent ahead of held TurnAccepted"
    );

    // Step 3: TurnAccepted delivery fails in outage; TurnFinished is persisted durably when SQLite
    // is healthy, or retained in fallback while unavailable, and NEVER overtakes TurnAccepted!
    release_outage.send(()).unwrap();
    let failed = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(!failed.progressed);
    assert_eq!(failed.drained_fallback, 0);
    driver.finish_report_task(failed, &outage_rep);
    assert_eq!(
        driver.fallback_outcomes.get(&key),
        Some(&vec![ScheduleRunOutcome::TurnFinished {}])
    );

    // Step 3b: On a subsequent pass while the link is STILL offline (outage_rep), TurnFinished
    // persists durably to SQLite and drains out of volatile fallback_outcomes without tight-looping!
    driver.resume_unacknowledged(&outage_rep).await;
    let persisted = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(!persisted.progressed);
    assert_eq!(persisted.drained_fallback, 1);
    driver.finish_report_task(persisted, &outage_rep);
    assert!(!driver.fallback_outcomes.contains_key(&key));

    // Step 4: Link recovers (even across a fresh reopened driver); delivers TurnAccepted then TurnFinished!
    let mut reopened = reopened_driver(&path, executor(), clock.clone()).await;
    let (restored, mut received) = wire(None);
    let restored_rep = fixed_reporter(restored);
    reopened.resume_unacknowledged(&restored_rep).await;
    let recovered = reopened.report_tasks.join_next().await.unwrap().unwrap();
    assert!(recovered.progressed);
    reopened.finish_report_task(recovered, &restored_rep);
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at
        }
    );
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnFinished {}
    );
    assert!(
        reopened
            .attempt_store
            .unacknowledged(10, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn full_fallback_queue_shares_capacity_with_healthy_persisted_reports() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let healthy = scheduled_start(95);
    let clock = Arc::new(router_clock::ManualClock::new(healthy.due_at));
    seed_accepted(&path, &healthy, healthy.due_at).await;
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;
    // Fill 32 volatile fallback entries ahead of the healthy persisted report.
    for ordinal in 0..MAX_REPORT_TASKS {
        let blocked = scheduled_start(300 + u16::try_from(ordinal).unwrap());
        driver.fallback_outcomes.insert(
            (blocked.run_id, blocked.attempt),
            vec![ScheduleRunOutcome::TurnFinished {}],
        );
    }
    let healthy_id = healthy.run_id.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let make_reporter = move |run_id: ScheduleRunId, _| -> Arc<dyn OutboundDelivery> {
        Arc::new(Wire {
            arrived: tx.clone(),
            hold_acceptance: tokio::sync::Mutex::new(None),
            acknowledge: run_id == healthy_id,
        })
    };
    driver.resume_unacknowledged(&make_reporter).await;
    let mut delivered_healthy = false;
    while let Some(joined) = driver.report_tasks.join_next().await {
        let done = joined.unwrap();
        if done.key.0 == healthy.run_id && done.progressed {
            delivered_healthy = true;
        }
        driver.finish_report_task(done, &make_reporter);
    }
    assert!(
        delivered_healthy,
        "healthy persisted report must not be starved by 32 fallback entries"
    );
    assert!(rx.try_recv().is_ok());
}
