use super::*;
#[tokio::test]
async fn graceful_stop_records_start_failed_for_committed_but_undispatched_admission() {
    use std::sync::atomic::AtomicUsize;

    struct PauseAfterCommitStore {
        inner: Arc<Mutex<ScheduleAttemptStore>>,
        committed: Notify,
        release_return: Notify,
    }
    impl ScheduleAttemptStorePort for PauseAfterCommitStore {
        fn admit<'call>(
            &'call self,
            start: &'call StartScheduleRun,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
            Box::pin(async move {
                let res = self.inner.admit(start, now).await;
                self.committed.notify_one();
                self.release_return.notified().await;
                res
            })
        }
        fn record<'call>(
            &'call self,
            run_id: &'call ScheduleRunId,
            attempt: StartAttempt,
            outcome: &'call ScheduleRunOutcome,
            now: Timestamp,
        ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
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

    struct CountingExecutor(AtomicUsize);
    impl ScheduleRunExecutionPort for CountingExecutor {
        fn execute<'run>(
            &'run self,
            _start: StartScheduleRun,
            _reporter: &'run dyn ScheduleRunReporter,
        ) -> ScheduleRunFuture<'run> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(()))
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(406);
    let clock = Arc::new(ManualClock::new(start.due_at));
    let raw_store = Arc::new(Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()));
    let store = Arc::new(PauseAfterCommitStore {
        inner: raw_store,
        committed: Notify::new(),
        release_return: Notify::new(),
    });
    let executor = Arc::new(CountingExecutor(AtomicUsize::new(0)));
    let (calls_tx, calls_rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let this_mac = target();

    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        (ChannelCalls(calls_rx), futures_util::stream::pending()),
        this_mac.clone(),
        executor.clone(),
        clock.clone(),
        store.clone(),
        stop_rx,
        |_, _| Arc::new(DiscardDelivery),
    ));

    let (reply_tx, reply_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                start.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = reply_tx.send(res);
            }),
        })
        .unwrap();

    // Wait until admit_and_claim HAS COMMITTED to SQLite, then trigger graceful stop BEFORE
    // admit_task returns so stop wins the biased select ahead of finish_admit_task.
    store.committed.notified().await;
    stop_tx.send_replace(true);
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    store.release_return.notify_one();
    loop_task.await.unwrap();

    assert_eq!(reply_rx.await.unwrap(), Err(LinkCallRefusal::CentralFault));
    assert_eq!(executor.0.load(Ordering::SeqCst), 0);

    // Reopening SQLite must find StartFailed(MacOffline) persisted, NOT a stranded empty claim!
    let mut reopened = ScheduleAttemptStore::open(&path).await.unwrap();
    let pending = reopened
        .pending_for(&start.run_id, start.attempt)
        .await
        .unwrap()
        .expect("committed-but-undispatched claim must carry StartFailed outcome");
    assert_eq!(
        pending.outcomes,
        vec![ScheduleRunOutcome::StartFailed {
            reason: workspace_model::s4b_schedule_wire::StartFailureReason::MacOffline,
        }]
    );
}

#[tokio::test]
async fn delayed_outbound_frame_respects_remaining_reply_budget() {
    use crate::schedule_attempt_book::BoundedAttemptStore;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let mut expired = scheduled_start(407);
    expired.reply_budget_ms = Some(800); // Below 1s SQLite busy margin -> immediate refusal.
    let mut tight = scheduled_start(408);
    tight.reply_budget_ms = Some(1500); // Only 500ms lock budget left after 1s SQLite margin.

    let clock = Arc::new(ManualClock::new(expired.due_at));
    let raw_store = ScheduleAttemptStore::open(&path).await.unwrap();
    let (calls_tx, calls_rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    let bounded = Arc::new(BoundedAttemptStore::new(
        raw_store,
        clock.clone(),
        stop_rx.clone(),
    ));
    let this_mac = target();

    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        (ChannelCalls(calls_rx), futures_util::stream::pending()),
        this_mac.clone(),
        Arc::new(FinishImmediately),
        clock.clone(),
        bounded.clone(),
        stop_rx,
        |_, _| Arc::new(DiscardDelivery),
    ));

    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    // Case A: Severely delayed frame (800ms remaining < 1s SQLite margin) refuses immediately
    // even when the store mutex is completely free!
    let (expired_tx, expired_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                expired.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = expired_tx.send(res);
            }),
        })
        .unwrap();
    assert_eq!(
        expired_rx.await.unwrap(),
        Err(LinkCallRefusal::CentralFault),
        "delayed frame below SQLite margin must refuse immediately"
    );

    // Case B: Delayed frame with 1500ms remaining gets only 500ms lock budget (NOT a fresh 2s).
    let guard = bounded.store_mutex().lock().await;
    let (tight_tx, tight_rx) = oneshot::channel();
    calls_tx
        .send(ReceivedCall {
            request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                this_mac.organization_id.clone(),
                tight.clone(),
            ))),
            reply: Box::new(move |res| {
                let _ = tight_tx.send(res);
            }),
        })
        .unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_millis(500)).unwrap();
    assert_eq!(
        tight_rx.await.unwrap(),
        Err(LinkCallRefusal::CentralFault),
        "delayed frame must expire at remaining_ms - 1000ms instead of a fresh 2s lock budget"
    );
    drop(guard);

    stop_tx.send_replace(true);
    loop_task.await.unwrap();

    let mut reopened = ScheduleAttemptStore::open(&path).await.unwrap();
    assert!(
        reopened
            .pending_for(&expired.run_id, expired.attempt)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .pending_for(&tight.run_id, tight.attempt)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn graceful_stop_settles_unsubmitted_and_preparation_claims_but_preserves_submitted() {
    use switchboard_machine_core_store::ScheduleAttemptClaim;

    struct PreparationExecutor {
        prep_run: ScheduleRunId,
        submitted_run: ScheduleRunId,
        prep_entered: Notify,
        submitted_entered: Notify,
    }
    impl ScheduleRunExecutionPort for PreparationExecutor {
        fn execute<'run>(
            &'run self,
            start: StartScheduleRun,
            reporter: &'run dyn ScheduleRunReporter,
        ) -> ScheduleRunFuture<'run> {
            Box::pin(async move {
                if start.run_id == self.prep_run {
                    // Actively awaiting session preparation BEFORE mark_submission_started().
                    self.prep_entered.notify_one();
                    std::future::pending::<()>().await;
                } else if start.run_id == self.submitted_run {
                    // Passed preparation and entered provider submission point of no return.
                    reporter.mark_submission_started();
                    self.submitted_entered.notify_one();
                    std::future::pending::<()>().await;
                }
            })
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let queued = scheduled_start(409);
    let preparing = scheduled_start(410);
    let submitted = scheduled_start(411);
    let clock = Arc::new(ManualClock::new(queued.due_at));
    let mut raw = ScheduleAttemptStore::open(&path).await.unwrap();
    for s in [&queued, &preparing, &submitted] {
        assert_eq!(
            raw.admit_and_claim(&s.run_id, s.attempt, s.due_at)
                .await
                .unwrap(),
            ScheduleAttemptClaim::Execute
        );
    }
    let executor = Arc::new(PreparationExecutor {
        prep_run: preparing.run_id.clone(),
        submitted_run: submitted.run_id.clone(),
        prep_entered: Notify::new(),
        submitted_entered: Notify::new(),
    });
    let mut driver = AttemptDriver::new(executor.clone(), clock.clone(), Arc::new(Mutex::new(raw)));

    // 1. Dispatch `preparing` and wait until it is actively held in session preparation.
    driver.dispatch(preparing.clone(), StartAdmission::Execute, &|_, _| {
        Arc::new(DiscardDelivery)
    });
    executor.prep_entered.notified().await;

    // 2. Dispatch `submitted` and wait until it crosses mark_submission_started().
    driver.dispatch(submitted.clone(), StartAdmission::Execute, &|_, _| {
        Arc::new(DiscardDelivery)
    });
    executor.submitted_entered.notified().await;

    // 3. Dispatch `queued` and stop immediately without yielding so its observer never runs.
    driver.dispatch(queued.clone(), StartAdmission::Execute, &|_, _| {
        Arc::new(DiscardDelivery)
    });
    // With no link only the disk can take them.
    driver
        .finish_on_stop(&|_, _| Arc::new(DiscardDelivery) as Arc<dyn OutboundDelivery>)
        .await;

    let mut reopened = ScheduleAttemptStore::open(&path).await.unwrap();
    for (label, s) in [("queued", &queued), ("preparing", &preparing)] {
        let settled = reopened
            .pending_for(&s.run_id, s.attempt)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{label} claim must record StartFailed(MacOffline) on stop"));
        assert_eq!(
            settled.outcomes,
            vec![ScheduleRunOutcome::StartFailed {
                reason: workspace_model::s4b_schedule_wire::StartFailureReason::MacOffline,
            }]
        );
    }
    assert!(
        reopened
            .pending_for(&submitted.run_id, submitted.attempt)
            .await
            .unwrap()
            .is_none(),
        "claim past mark_submission_started must preserve empty claim without false StartFailed"
    );
}
