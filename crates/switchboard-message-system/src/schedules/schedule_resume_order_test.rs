use super::*;
async fn hear_and_save(
    driver: &mut AttemptDriver,
    key: &ReportKey,
    outcome: ScheduleRunOutcome,
    make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
) {
    driver.hear((key.clone(), outcome));
    let saved = driver.save_tasks.join_next().await.unwrap().unwrap();
    driver.finish_save(saved, make_reporter);
}

/// A driver whose run was claimed and accepted, with the report of that held on the wire.
async fn driver_with_held_acceptance(
    path: &std::path::Path,
    start: &StartScheduleRun,
    clock: &Arc<router_clock::ManualClock>,
) -> (
    AttemptDriver,
    impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    mpsc::UnboundedReceiver<ScheduleRunOutcome>,
    oneshot::Sender<()>,
) {
    let mut driver = reopened_driver(path, executor(), clock.clone()).await;
    assert!(matches!(
        driver.admit(start).await.unwrap(),
        StartAdmission::Execute
    ));
    let (release, held) = oneshot::channel();
    let (outage, mut sent) = mpsc::unbounded_channel();
    let reporter = fixed_reporter(Arc::new(Wire {
        arrived: outage,
        hold_acceptance: tokio::sync::Mutex::new(Some(held)),
        acknowledge: false,
    }));
    let accepted = ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: start.due_at,
    };
    let key = (start.run_id.clone(), start.attempt);
    hear_and_save(&mut driver, &key, accepted.clone(), &reporter).await;
    assert_eq!(sent.recv().await, Some(accepted));
    (driver, reporter, sent, release)
}

/// The next Router reports the whole run, in order, and Central's answer settles it.
async fn assert_reopened_reports_the_whole_run(
    path: &std::path::Path,
    start: &StartScheduleRun,
    clock: &Arc<router_clock::ManualClock>,
) {
    let mut reopened = reopened_driver(path, executor(), clock.clone()).await;
    let (restored, mut received) = wire(None);
    let restored_rep = fixed_reporter(restored);
    drive_resume(&mut reopened, &restored_rep).await;
    let recovered = reopened.report_tasks.join_next().await.unwrap().unwrap();
    assert!(recovered.progressed);
    reopened.finish_report_task(recovered, &restored_rep);
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnAccepted {
            run_session_id: None,
            accepted_at: start.due_at
        }
    );
    assert_eq!(received.try_recv().unwrap(), ScheduleRunOutcome::finished());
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
async fn an_end_never_overtakes_a_held_acceptance_and_reaches_the_disk_meanwhile() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(94);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let key = (start.run_id.clone(), start.attempt);
    let (mut driver, outage_rep, mut sent, release) =
        driver_with_held_acceptance(&path, &start, &clock).await;

    // Act: the turn ends while its acceptance is still on the wire.
    hear_and_save(
        &mut driver,
        &key,
        ScheduleRunOutcome::finished(),
        &outage_rep,
    )
    .await;

    // Assert: not sent ahead, on disk already, and reported whole by the next Router even if
    // this one goes before the wire answers.
    assert!(
        sent.try_recv().is_err(),
        "TurnFinished must never be sent ahead of held TurnAccepted"
    );
    assert!(driver.active_reports.contains(&key));
    assert!(driver.pending_followup.contains(&key));
    assert!(
        !driver.kept.contains(&key),
        "an ended run that is on disk whole is let go"
    );
    drop(driver);
    drop(release);
    assert_reopened_reports_the_whole_run(&path, &start, &clock).await;
}

#[tokio::test]
async fn graceful_stop_saves_an_end_nobody_took_up_yet_while_acceptance_in_flight() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(96);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let key = (start.run_id.clone(), start.attempt);
    let (mut driver, outage_rep, _sent, _release) =
        driver_with_held_acceptance(&path, &start, &clock).await;
    // The observer has handed the end over; the driver has not taken it up.
    driver
        .heard_tx
        .send((key.clone(), ScheduleRunOutcome::finished()))
        .unwrap();

    driver.finish_on_stop(&outage_rep).await;
    assert!(!driver.kept.contains(&key));
    drop(driver);

    assert_reopened_reports_the_whole_run(&path, &start, &clock).await;
}

#[tokio::test]
async fn many_unsaved_runs_share_capacity_with_healthy_persisted_reports() {
    struct RejectBlockedWrites {
        inner: Arc<dyn ScheduleAttemptStorePort>,
        healthy: ScheduleRunId,
    }
    impl ScheduleAttemptStorePort for RejectBlockedWrites {
        fn admit<'call>(
            &'call self,
            start: &'call StartScheduleRun,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
            self.inner.admit(start, now)
        }
        fn record<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
            outcome: &'call ScheduleRunOutcome,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
            if *run_id != self.healthy {
                return Box::pin(std::future::ready(Err(ScheduleAttemptStoreError::Corrupt)));
            }
            self.inner.record(run_id, attempt, outcome, now)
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
    let healthy = scheduled_start(95);
    let clock = Arc::new(router_clock::ManualClock::new(healthy.due_at));
    seed_accepted(&path, &healthy, healthy.due_at).await;
    let base = reopened_driver(&path, executor(), clock.clone()).await;
    let store: Arc<dyn ScheduleAttemptStorePort> = Arc::new(RejectBlockedWrites {
        inner: base.attempt_store,
        healthy: healthy.run_id.clone(),
    });
    let mut driver = AttemptDriver::new(executor(), clock.clone(), store);
    // 32 runs whose SQLite writes still fail, ahead of the healthy row.
    for ordinal in 0..MAX_REPORT_TASKS {
        let blocked = scheduled_start(300 + u16::try_from(ordinal).unwrap());
        driver.kept.heard(
            (blocked.run_id, blocked.attempt),
            ScheduleRunOutcome::StartFailed {
                reason: StartFailureReason::MacOffline,
            },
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
    drive_resume(&mut driver, &make_reporter).await;
    let saved = driver.save_tasks.join_next().await.unwrap().unwrap();
    driver.finish_save(saved, &make_reporter);
    assert_eq!(
        driver.kept.len(),
        MAX_REPORT_TASKS,
        "unsaved runs must stay kept while SQLite writes fail"
    );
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
        "healthy persisted report must not be starved by 32 unsaved runs"
    );
    assert!(rx.try_recv().is_ok());
}
