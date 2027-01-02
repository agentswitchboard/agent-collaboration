#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use central_link_protocol::schedule_rpc::start_schedule_run_envelope;
use central_link_protocol::{
    CentralCall, CentralCallReply, TypedCallResult, schedule_rpc::ScheduleRunReportReply,
};
use switchboard_central_link::link_driver::simulated_link::SimulatedLink;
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

    fn refuse_the_rest(&mut self) {
        self.0.close();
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
            run_session_id: None,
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
        let finished = ScheduleRunOutcome::finished();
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
    drive_resume(&mut reopened, &rep).await;
    let done = reopened.report_tasks.join_next().await.unwrap().unwrap();
    assert!(done.progressed);
    assert_eq!(done.key, (start.run_id.clone(), start.attempt));
    reopened.finish_report_task(done, &rep);
    assert_eq!(received.try_recv().unwrap(), ScheduleRunOutcome::finished());
    assert!(received.try_recv().is_err());
    assert_all_acknowledged(reopened.attempt_store.as_ref()).await;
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
    let ids = seed_accepted_page(&path, base, 33).await;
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
    drive_resume(&mut driver, &make_reporter).await;
    while let Some(joined) = driver.report_tasks.join_next().await {
        let done = joined.unwrap();
        assert!(!done.progressed);
        driver.finish_report_task(done, &make_reporter);
    }
    assert!(driver.resume_cursor.is_some());
    drive_resume(&mut driver, &make_reporter).await;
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
async fn many_reports_on_their_way_refuse_no_start() {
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
                outstanding: true,
                told: 0,
            }
        });
    }
    let unclaimed = scheduled_start(51);
    assert!(matches!(
        driver.admit(&unclaimed).await.unwrap(),
        StartAdmission::Execute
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
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let mut store = self.inner.lock().await;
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
        (ChannelCalls(calls_rx), futures_util::stream::pending()),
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
    let drive = drain_driver_and_note(&mut driver, &rep, || {
        if let Some(tx) = observed_done.take() {
            let _ = tx.send(());
        }
    });
    tokio::join!(drive, async {
        observed_wait.await.unwrap();
        clock.advance(Duration::from_secs(2)).unwrap();
        release_sqlite.send(()).unwrap();
        assert_eq!(
            received.recv().await,
            Some(ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at: start.due_at
            })
        );
        assert_eq!(received.recv().await, Some(ScheduleRunOutcome::finished()));
    });
}

#[tokio::test]
async fn partial_capacity_advances_resume_cursor_only_through_queued_rows() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let base: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(base));
    let ids = seed_accepted_page(&path, base, 3).await;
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
                outstanding: true,
                told: 0,
            }
        });
    }
    let (tx, _rx) = mpsc::unbounded_channel();
    let rep = fixed_reporter(Arc::new(Wire {
        arrived: tx,
        hold_acceptance: tokio::sync::Mutex::new(None),
        acknowledge: false,
    }));
    drive_resume(&mut driver, &rep).await;
    let first_cursor = driver.resume_cursor.expect("cursor after row 1");
    let done1 = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done1.key.0, ids[0]);
    driver.finish_report_task(done1, &rep);

    drive_resume(&mut driver, &rep).await;
    let second_cursor = driver.resume_cursor.expect("cursor after row 2");
    assert!(second_cursor.row_id > first_cursor.row_id);
    let done2 = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done2.key.0, ids[1]);
    driver.finish_report_task(done2, &rep);

    drive_resume(&mut driver, &rep).await;
    let done3 = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done3.key.0, ids[2]);
}

async fn seed_accepted_page(
    path: &std::path::Path,
    base: Timestamp,
    count: u16,
) -> Vec<ScheduleRunId> {
    let mut store = ScheduleAttemptStore::open(path).await.unwrap();
    let mut ids = Vec::new();
    for ordinal in 1..=count {
        let start = scheduled_start(ordinal);
        let at = base + chrono::TimeDelta::seconds(i64::from(ordinal));
        save_acceptance(&mut store, &start, at).await;
        ids.push(start.run_id);
    }
    store.close().await.unwrap();
    ids
}

async fn seed_accepted(path: &std::path::Path, start: &StartScheduleRun, at: Timestamp) {
    let mut store = ScheduleAttemptStore::open(path).await.unwrap();
    save_acceptance(&mut store, start, at).await;
    store.close().await.unwrap();
}

async fn save_acceptance(
    store: &mut ScheduleAttemptStore,
    start: &StartScheduleRun,
    at: Timestamp,
) {
    store
        .admit_and_claim(&start.run_id, start.attempt, at)
        .await
        .unwrap();
    let accepted = ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: at,
    };
    store
        .record_outcome(&start.run_id, start.attempt, &accepted, at)
        .await
        .unwrap();
}

#[tokio::test]
async fn deferred_report_waits_for_reconnect_instead_of_tight_looping() {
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
    let (reconnected, mut notices) = mpsc::unbounded_channel::<()>();
    let reconnects = futures_util::stream::poll_fn(move |cx| notices.poll_recv(cx));
    let loop_task = tokio::spawn(run_schedule_calls_with_reporter(
        (ChannelCalls(calls_rx), reconnects),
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
        "deferred report must NOT tight-loop before reconnect"
    );

    clock.advance(Duration::from_secs(600)).unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(attempts_rx.try_recv().is_err());
    reconnected.send(()).unwrap();
    assert!(attempts_rx.recv().await.is_some());
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(attempts_rx.try_recv().is_err());

    stop_tx.send_replace(true);
    loop_task.await.unwrap();
}

/// Lets the driver take one outcome and give the disk its turn.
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

#[path = "schedules/schedule_resume_order_test.rs"]
mod resume_order;

async fn assert_all_acknowledged(store: &dyn ScheduleAttemptStorePort) {
    let pending = store.unacknowledged(10, None).await.unwrap();
    assert!(pending.items.is_empty());
}

async fn schedule_link(
    clock: Arc<router_clock::ManualClock>,
) -> (SimulatedLink, ScheduleRunTarget) {
    let target = ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    };
    let socket = SimulatedLink::start(
        clock,
        crate::WorkLinkEnrollment {
            organization_id: target.organization_id.clone(),
            machine_id: target.machine_id.clone(),
            enrollment_id: OTHER_MACHINE.to_owned().try_into().unwrap(),
        },
    )
    .await
    .unwrap();
    (socket, target)
}

fn acceptance(start: &StartScheduleRun) -> ScheduleRunOutcome {
    ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: start.due_at,
    }
}

async fn refuse_acceptance(socket: &mut SimulatedLink, start: &StartScheduleRun) {
    let (id, call) = socket.next_call().await.unwrap();
    let CentralCall::ReportScheduleRunOutcome(report) = call else {
        panic!("unexpected work")
    };
    assert_eq!(report.body.run_id, start.run_id);
    assert_eq!(report.body.attempt, start.attempt);
    assert_eq!(report.body.outcome, acceptance(start));
    let reason = LinkCallRefusal::CentralFault;
    socket
        .answer(id, TypedCallResult::Refused { reason })
        .await
        .unwrap();
}

async fn record_report(
    socket: &mut SimulatedLink,
    start: &StartScheduleRun,
    expected: ScheduleRunOutcome,
) {
    let (id, call) = socket.next_call().await.unwrap();
    let CentralCall::ReportScheduleRunOutcome(report) = call else {
        panic!("unexpected work")
    };
    assert_eq!(report.body.run_id, start.run_id);
    assert_eq!(report.body.attempt, start.attempt);
    assert_eq!(report.body.outcome, expected);
    let body = ScheduleRunReportReply {
        run_id: start.run_id.clone(),
        attempt: start.attempt,
        report_kind: report.body.outcome.kind(),
        result: ScheduleRunReportResult::Recorded {},
    };
    socket
        .answer(
            id,
            TypedCallResult::Answered {
                reply: CentralCallReply::ReportScheduleRunOutcome(
                    serde_json::from_value(serde_json::json!({"target":report.target,"body":body}))
                        .unwrap(),
                ),
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn owed_work_retries_a_durable_report_on_the_same_socket() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(82);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    seed_accepted(&path, &start, start.due_at).await;
    let (mut socket, target) = schedule_link(clock.clone()).await;
    let store = Arc::new(tokio::sync::Mutex::new(
        ScheduleAttemptStore::open(&path).await.unwrap(),
    ));
    let (stop, stopped) = watch::channel(false);
    let calls = socket.calls();
    let driver = tokio::spawn(run_schedule_calls(
        socket.mac_calls(),
        target,
        executor(),
        calls.clone(),
        clock.clone(),
        store.clone(),
        stopped,
    ));

    for delay in [5, 30, 60] {
        refuse_acceptance(&mut socket, &start).await;
        if delay < 60 {
            let distance = Duration::from_secs(delay);
            let due = clock.monotonic_now().after(distance);
            // A completed frame write also checked a 5s deadline. Only a live wait
            // proves the consumer has processed this refusal and armed its retry.
            while !clock
                .active_waits()
                .iter()
                .any(|wait| wait.deadline == due && wait.first_polled_at.is_some())
            {
                tokio::task::yield_now().await;
            }
            if delay == 30 {
                clock.advance(Duration::from_secs(15)).unwrap();
                socket.heartbeat().await.unwrap();
                clock.advance(Duration::from_secs(15)).unwrap();
            } else {
                clock.advance(distance).unwrap();
            }
        } else {
            while calls.owed_health_deadline_for_test().is_none() {
                assert!(!driver.is_finished());
                tokio::task::yield_now().await;
            }
            assert_eq!(
                calls.owed_health_deadline_for_test(),
                Some(clock.monotonic_now().after(Duration::from_secs(60)))
            );
            for seconds in [5, 20, 20, 20] {
                clock.advance(Duration::from_secs(seconds)).unwrap();
                socket.heartbeat().await.unwrap();
                tokio::task::yield_now().await;
            }
        }
    }
    record_report(&mut socket, &start, acceptance(&start)).await;
    while calls.owed_slots_for_test() != 0 {
        tokio::task::yield_now().await;
    }
    assert_all_acknowledged(store.as_ref()).await;
    stop.send_replace(true);
    driver.await.unwrap();
}

#[tokio::test]
async fn saved_finish_interrupts_long_wait() {
    check_long_wait(ScheduleEvent::Finished, false).await;
    check_long_wait(ScheduleEvent::Finished, true).await;
}

#[tokio::test]
async fn repeated_start_interrupts_long_wait() {
    check_long_wait(ScheduleEvent::RepeatedStart, false).await;
    check_long_wait(ScheduleEvent::RepeatedStart, true).await;
    check_long_wait(ScheduleEvent::ReplayAfterAck, false).await;
}

enum ScheduleEvent {
    Finished,
    RepeatedStart,
    ReplayAfterAck,
}

async fn check_long_wait(event: ScheduleEvent, refuse_again: bool) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(83);
    let key = (start.run_id.clone(), start.attempt);
    let accepted = acceptance(&start);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let (mut socket, target) = schedule_link(clock.clone()).await;
    let calls = socket.calls();
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;
    driver.owed = Some(calls.owed_work_slot());
    let places = Arc::new(Semaphore::new(REPORTS_IN_THE_LANE));
    let reporter = |run_id, attempt| -> Arc<dyn OutboundDelivery> {
        Arc::new(Reporter {
            central: calls.clone(),
            places: places.clone(),
            target: target.clone(),
            run_id,
            attempt,
        })
    };
    let admission = driver.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Execute));
    hear_and_save(&mut driver, &key, accepted.clone(), &reporter).await;
    for delay in [5, 30, 60] {
        refuse_acceptance(&mut socket, &start).await;
        let failed = driver.report_tasks.join_next().await.unwrap().unwrap();
        driver.finish_report_task(failed, &reporter);
        if delay == 60 {
            break;
        }
        if delay == 30 {
            clock.advance(Duration::from_secs(15)).unwrap();
            socket.heartbeat().await.unwrap();
        }
        clock.advance(Duration::from_secs(delay.min(15))).unwrap();
        let slot = driver.owed.as_ref().unwrap();
        let due = slot.wait_due_or_fast(clock.as_ref()).await;
        assert_eq!(due.as_slice(), std::slice::from_ref(&key));
        driver.schedule_delivery_for(key.clone(), &reporter, Vec::new());
    }
    let parked = clock.monotonic_now();
    assert_eq!(
        calls.owed_health_deadline_for_test(),
        Some(parked.after(Duration::from_secs(60)))
    );
    drive_resume(&mut driver, &reporter).await;
    assert!(driver.report_tasks.is_empty(), "a scan bypassed the wait");

    match event {
        ScheduleEvent::Finished => {
            let finished = ScheduleRunOutcome::finished();
            hear_and_save(&mut driver, &key, finished, &reporter).await;
            assert!(!driver.kept.contains(&key), "finish must be on disk");
        }
        ScheduleEvent::RepeatedStart | ScheduleEvent::ReplayAfterAck => {
            driver.finish_job(&key);
            if matches!(event, ScheduleEvent::ReplayAfterAck) {
                // Only the explicit list can supply the replay once the pending row clears.
                let store = &driver.attempt_store;
                store
                    .mark_acknowledged(&key.0, key.1, 1, clock.utc_now())
                    .await
                    .unwrap();
                assert_all_acknowledged(store.as_ref()).await;
            }
            let admission = driver.admit(&start).await.unwrap();
            assert!(
                matches!(&admission, StartAdmission::Replay(list) if list == std::slice::from_ref(&accepted))
            );
            driver.dispatch(start.clone(), admission, &reporter);
        }
    }
    assert_eq!(driver.report_tasks.len(), 1, "new event was deferred");
    assert_eq!(calls.owed_slots_for_test(), 0);
    if refuse_again {
        refuse_acceptance(&mut socket, &start).await;
        let failed = driver.report_tasks.join_next().await.unwrap().unwrap();
        driver.finish_report_task(failed, &reporter);
        assert_eq!(clock.monotonic_now(), parked);
        assert!(driver.owed.as_ref().unwrap().is_waiting(&key));
        assert_eq!(calls.owed_health_deadline_for_test(), None);
        drive_resume(&mut driver, &reporter).await;
        assert!(driver.report_tasks.is_empty());
        return;
    }
    record_report(&mut socket, &start, accepted).await;
    if matches!(event, ScheduleEvent::Finished) {
        record_report(&mut socket, &start, ScheduleRunOutcome::finished()).await;
    }
    let done = driver.report_tasks.join_next().await.unwrap().unwrap();
    driver.finish_report_task(done, &reporter);
    assert_eq!(clock.monotonic_now(), parked);
    assert_eq!(calls.owed_slots_for_test(), 0);
    assert_all_acknowledged(driver.attempt_store.as_ref()).await;
}
