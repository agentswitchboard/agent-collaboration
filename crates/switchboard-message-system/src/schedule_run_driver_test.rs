#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use crate::schedule_run_port::{ScheduleRunFuture, ScheduleRunReporter};
use crate::schedule_run_reporter::{ReportDisposition, classify_report, deliver_pending_list};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome};
use central_link_protocol::{
    MacCall,
    schedule_rpc::{ScheduleRunReportResult, start_schedule_run_envelope},
};
use switchboard_coordination_ports::schedule_tools::Timestamp;
use switchboard_machine_core_store::ScheduleOutcomeWrite;
use tokio::sync::oneshot;

#[path = "schedule_run_driver_resume_test.rs"]
mod resume;

#[path = "schedule_run_driver_shutdown_test.rs"]
mod shutdown;

const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000001";
const MACHINE: &str = "019a0000-0000-7000-8000-000000000002";
const OTHER_MACHINE: &str = "019a0000-0000-7000-8000-000000000003";
const RUN: &str = "019a0000-0000-7000-8000-000000000004";
const SCHEDULE: &str = "019a0000-0000-7000-8000-000000000005";

async fn drive_resume(
    driver: &mut AttemptDriver,
    make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
) {
    driver.resume_unacknowledged(make_reporter);
    while let Some(joined) = driver.resume_scan_tasks.join_next().await {
        if let Ok(page) = joined {
            driver.finish_resume_scan(page, make_reporter);
        }
    }
}

#[tokio::test]
async fn only_the_addressed_mac_gets_the_start_and_correlated_receipt() {
    let this_mac = ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    };
    let start = StartScheduleRun {
        run_id: RUN.to_owned().try_into().unwrap(),
        schedule_id: SCHEDULE.parse().unwrap(),
        attempt: 1.try_into().unwrap(),
        due_at: "2026-12-03T17:00:00Z".parse().unwrap(),
        machine_id: this_mac.machine_id.clone(),
        session_id: "schedule-target".parse().unwrap(),
        frozen_instruction: "scheduled prompt".to_owned().try_into().unwrap(),
        open_if_unloaded: Default::default(),
        run_timeout_seconds: Default::default(),
        reply_budget_ms: None,
    };
    let mut envelope = start_schedule_run_envelope(this_mac.organization_id.clone(), start.clone());
    envelope.body.machine_id = OTHER_MACHINE.parse().unwrap();
    assert_eq!(
        validate_start(&this_mac, MacCall::StartScheduleRun(envelope.clone())).await,
        Err(LinkCallRefusal::WrongTarget),
    );
    envelope.body.machine_id = this_mac.machine_id.clone();
    let (checked, receipt) = validate_start(&this_mac, MacCall::StartScheduleRun(envelope))
        .await
        .unwrap();
    assert_eq!(checked, start);
    assert!(matches!(receipt, MacCallReply::StartScheduleRun(reply)
        if reply.target == this_mac && reply.body.run_id == start.run_id && reply.body.attempt == start.attempt));
}

#[test]
fn classifies_settled_retryable_and_deferred_report_outcomes_strictly() {
    use central_link_protocol::schedule_rpc::{ScheduleRunReportKind, ScheduleRunReportReply};
    assert_eq!(
        classify_report(CentralWorkOutcome::AnswerLost(CallEnding::TransportLost)),
        ReportDisposition::RetryNow
    );
    assert_eq!(
        classify_report(CentralWorkOutcome::NotReached(CallNotReached::Ended(
            CallEnding::Deadline
        ))),
        ReportDisposition::RetryNow
    );
    assert_eq!(
        classify_report(CentralWorkOutcome::AnswerLost(CallEnding::DriverDropped)),
        ReportDisposition::Defer
    );
    assert_eq!(
        classify_report(CentralWorkOutcome::NotReached(CallNotReached::Ended(
            CallEnding::DriverDropped
        ))),
        ReportDisposition::Defer
    );
    assert_eq!(
        classify_report(CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::AuthorityLapsed {
                cause: central_link_protocol::MachineLinkCloseCode::Revoked,
            }
        )),
        ReportDisposition::Defer
    );
    assert_eq!(
        classify_report(CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::NotPermitted
        )),
        ReportDisposition::Settled
    );
    for result in [
        ScheduleRunReportResult::Recorded {},
        ScheduleRunReportResult::AlreadyRecorded {},
        ScheduleRunReportResult::StaleAttempt {},
        ScheduleRunReportResult::UnknownRun {},
    ] {
        assert_eq!(
            classify_report(CentralWorkOutcome::Answered(ScheduleRunReportReply {
                run_id: RUN.to_owned().try_into().unwrap(),
                attempt: StartAttempt::AT_MARK,
                report_kind: ScheduleRunReportKind::TurnAccepted,
                result,
            })),
            ReportDisposition::Settled
        );
    }
}

pub(super) fn scheduled_start(ordinal: u16) -> StartScheduleRun {
    StartScheduleRun {
        run_id: format!("019a0000-0000-7000-8000-00000000{ordinal:04x}")
            .try_into()
            .unwrap(),
        schedule_id: "019a0000-0000-7000-8000-000000000004".parse().unwrap(),
        attempt: StartAttempt::AT_MARK,
        due_at: "2026-12-03T17:00:00Z".parse().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
        session_id: "schedule-target".parse().unwrap(),
        frozen_instruction: "scheduled prompt".to_owned().try_into().unwrap(),
        open_if_unloaded: Default::default(),
        run_timeout_seconds: 1.try_into().unwrap(),
        reply_budget_ms: None,
    }
}

pub(super) struct Executor {
    pub(super) invocations: std::sync::atomic::AtomicUsize,
    pub(super) finish: Option<tokio::sync::Mutex<Option<oneshot::Receiver<()>>>>,
    pub(super) hold_observation: bool,
    pub(super) silent: bool,
}

impl ScheduleRunExecutionPort for Executor {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            self.invocations
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            reporter
                .report(ScheduleRunOutcome::TurnAccepted {
                    accepted_at: start.due_at,
                })
                .await;
            if self.silent {
                std::future::pending::<()>().await;
            }
            if let Some(finish) = &self.finish
                && let Some(signal) = finish.lock().await.take()
            {
                let _ = signal.await;
            }
            reporter.report(ScheduleRunOutcome::TurnFinished {}).await;
            if self.hold_observation {
                std::future::pending().await
            }
        })
    }
}

pub(super) struct Wire {
    pub(super) arrived: mpsc::UnboundedSender<ScheduleRunOutcome>,
    pub(super) hold_acceptance: tokio::sync::Mutex<Option<oneshot::Receiver<()>>>,
    pub(super) acknowledge: bool,
}

impl OutboundDelivery for Wire {
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let accepted = matches!(outcome, ScheduleRunOutcome::TurnAccepted { .. });
            let _ = self.arrived.send(outcome);
            if accepted && let Some(reply) = self.hold_acceptance.lock().await.take() {
                let _ = reply.await;
            }
            self.acknowledge
        })
    }
}

pub(super) fn wire(
    hold: Option<oneshot::Receiver<()>>,
) -> (Arc<Wire>, mpsc::UnboundedReceiver<ScheduleRunOutcome>) {
    let (arrived, received) = mpsc::unbounded_channel();
    (
        Arc::new(Wire {
            arrived,
            hold_acceptance: tokio::sync::Mutex::new(hold),
            acknowledge: true,
        }),
        received,
    )
}

pub(super) fn fixed_reporter(
    outbound: Arc<Wire>,
) -> impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery> {
    move |_, _| outbound.clone() as Arc<dyn OutboundDelivery>
}

pub(super) async fn reopened_driver(
    path: &std::path::Path,
    executor: Arc<Executor>,
    clock: Arc<router_clock::ManualClock>,
) -> AttemptDriver {
    let store = switchboard_machine_core_store::ScheduleAttemptStore::open(path)
        .await
        .unwrap();
    AttemptDriver::new(executor, clock, Arc::new(tokio::sync::Mutex::new(store)))
}

pub(super) fn executor() -> Arc<Executor> {
    Arc::new(Executor {
        invocations: 0.into(),
        finish: None,
        hold_observation: false,
        silent: false,
    })
}

pub(super) async fn drain_driver(
    driver: &mut AttemptDriver,
    make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
) {
    while !driver.jobs.is_empty()
        || !driver.persist_tasks.is_empty()
        || !driver.report_tasks.is_empty()
    {
        tokio::select! {
            Some(_) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {}
            Some(_) = driver.persist_tasks.join_next(), if !driver.persist_tasks.is_empty() => {}
            Some(notice) = driver.persist_events_rx.recv() => {
                driver.handle_persist_notice(notice, make_reporter);
            }
            Some(done) = driver.report_tasks.join_next(), if !driver.report_tasks.is_empty() => {
                driver.finish_report_task(done.unwrap(), make_reporter);
            }
        }
    }
    while let Ok(notice) = driver.persist_events_rx.try_recv() {
        driver.handle_persist_notice(notice, make_reporter);
    }
    while let Some(done) = driver.report_tasks.join_next().await {
        driver.finish_report_task(done.unwrap(), make_reporter);
    }
}

#[tokio::test]
async fn restart_replays_the_accepted_and_finished_outcomes_without_executing_twice() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(31);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let executor = executor();
    {
        let mut first = reopened_driver(&path, executor.clone(), clock.clone()).await;
        let admission = first.admit(&start).await.unwrap();
        assert!(matches!(admission, StartAdmission::Execute));
        let (lost_tx, _discarded) = mpsc::unbounded_channel();
        let lost = Arc::new(Wire {
            arrived: lost_tx,
            hold_acceptance: tokio::sync::Mutex::new(None),
            acknowledge: false,
        });
        let rep = fixed_reporter(lost);
        first.dispatch(start.clone(), admission, &rep);
        drain_driver(&mut first, &rep).await;
    }
    let mut second = reopened_driver(&path, executor.clone(), clock.clone()).await;
    let admission = second.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Replay(_)));
    let (restored, mut received) = wire(None);
    let rep = fixed_reporter(restored);
    second.dispatch(start.clone(), admission, &rep);
    let done = second.report_tasks.join_next().await.unwrap().unwrap();
    assert_eq!(done.key, (start.run_id.clone(), start.attempt));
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
    assert_eq!(
        executor
            .invocations
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}

#[tokio::test]
async fn restart_after_claim_before_execution_never_dispatches_that_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(31);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let executor = executor();
    {
        let first = reopened_driver(&path, executor.clone(), clock.clone()).await;
        assert!(matches!(
            first.admit(&start).await.unwrap(),
            StartAdmission::Execute
        ));
    }
    let mut second = reopened_driver(&path, executor.clone(), clock.clone()).await;
    let admission = second.admit(&start).await.unwrap();
    assert!(matches!(&admission, StartAdmission::Replay(outcomes) if outcomes.is_empty()));
    let rep = fixed_reporter(wire(None).0);
    second.dispatch(start, admission, &rep);
    assert!(second.jobs.is_empty());
    assert_eq!(
        executor
            .invocations
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[tokio::test]
async fn observation_deadline_releases_the_slot_while_both_outcomes_wait_on_the_slow_link() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(31);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let (finish, terminal) = oneshot::channel();
    let executor = Arc::new(Executor {
        invocations: 0.into(),
        finish: Some(tokio::sync::Mutex::new(Some(terminal))),
        hold_observation: true,
        silent: false,
    });
    let mut driver = reopened_driver(&path, executor, clock.clone()).await;
    let policy = driver.admit(&start).await.unwrap();
    let (accept_reply, held) = oneshot::channel();
    let (outbound, mut received) = wire(Some(held));
    let rep = fixed_reporter(outbound);
    driver.dispatch(start.clone(), policy, &rep);
    let store = driver.attempt_store.clone();
    let (released, slot) = oneshot::channel();
    let mut released = Some(released);
    let drive = async {
        while !driver.jobs.is_empty()
            || !driver.persist_tasks.is_empty()
            || !driver.report_tasks.is_empty()
        {
            tokio::select! {
                Some(_) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {
                    if let Some(tx) = released.take() {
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
    let scenario = async {
        assert_eq!(
            received.recv().await,
            Some(ScheduleRunOutcome::TurnAccepted {
                accepted_at: start.due_at
            })
        );
        clock.advance(Duration::from_millis(999)).unwrap();
        finish.send(()).unwrap();
        loop {
            let replay = store.admit(&start, false, clock.utc_now()).await.unwrap();
            if matches!(replay, StartAdmission::Replay(outcomes) if outcomes.len() == 2) {
                break;
            }
            tokio::task::yield_now().await;
        }
        clock.advance(Duration::from_millis(1)).unwrap();
        slot.await.unwrap();
        accept_reply.send(()).unwrap();
        assert_eq!(
            received.recv().await,
            Some(ScheduleRunOutcome::TurnFinished {})
        );
    };
    tokio::join!(drive, scenario);
}

#[tokio::test]
async fn a_full_mac_replays_prior_claims_without_reserving_the_ninth_run() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let first = scheduled_start(31);
    let clock = Arc::new(router_clock::ManualClock::new(first.due_at));
    let executor = Arc::new(Executor {
        invocations: 0.into(),
        finish: None,
        hold_observation: false,
        silent: true,
    });
    let mut driver = reopened_driver(&path, executor.clone(), clock.clone()).await;
    let (outbound, mut reports) = wire(None);
    let rep = fixed_reporter(outbound);
    for ordinal in 31..39 {
        let start = scheduled_start(ordinal);
        let admission = driver.admit(&start).await.unwrap();
        driver.dispatch(start, admission, &rep);
    }
    let ninth = scheduled_start(39);
    assert!(matches!(
        driver.admit(&ninth).await.unwrap(),
        StartAdmission::Full
    ));
    let replay = driver.admit(&first).await.unwrap();
    assert!(matches!(replay, StartAdmission::Replay(_)));

    let drive = drain_driver(&mut driver, &rep);
    let release = async {
        for _ in 0..8 {
            assert!(matches!(
                reports.recv().await,
                Some(ScheduleRunOutcome::TurnAccepted { .. })
            ));
        }
        clock.advance(Duration::from_secs(1)).unwrap();
    };
    tokio::join!(drive, release);
    let admission = driver.admit(&ninth).await.unwrap();
    assert!(matches!(admission, StartAdmission::Execute));
    driver.dispatch(ninth, admission, &rep);
    tokio::join!(drain_driver(&mut driver, &rep), async {
        assert!(matches!(
            reports.recv().await,
            Some(ScheduleRunOutcome::TurnAccepted { .. })
        ));
        clock.advance(Duration::from_secs(1)).unwrap();
    });
    assert_eq!(
        executor
            .invocations
            .load(std::sync::atomic::Ordering::Relaxed),
        9
    );
}

#[tokio::test]
async fn live_observer_releases_delivery_ownership_after_outage_so_replay_resumes_mid_turn() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(91);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let long_turn = Arc::new(Executor {
        invocations: 0.into(),
        finish: None,
        hold_observation: false,
        silent: true,
    });
    let mut driver = reopened_driver(&path, long_turn, clock.clone()).await;
    let admission = driver.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Execute));
    let (outage_tx, mut outage_rx) = mpsc::unbounded_channel();
    let outage_wire = Arc::new(Wire {
        arrived: outage_tx,
        hold_acceptance: tokio::sync::Mutex::new(None),
        acknowledge: false,
    });
    let outage_rep = fixed_reporter(outage_wire);
    driver.dispatch(start.clone(), admission, &outage_rep);

    let notice = driver.persist_events_rx.recv().await.unwrap();
    driver.handle_persist_notice(notice, &outage_rep);
    assert!(matches!(
        outage_rx.recv().await,
        Some(ScheduleRunOutcome::TurnAccepted { .. })
    ));
    let done = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(!done.progressed);
    assert_eq!(done.key, (start.run_id.clone(), start.attempt));
    driver.finish_report_task(done, &outage_rep);
    assert!(
        !driver.jobs.is_empty(),
        "provider turn observer must still be active"
    );

    let (restored, mut received) = wire(None);
    let restored_rep = fixed_reporter(restored);
    drive_resume(&mut driver, &restored_rep).await;
    let replayed = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(replayed.progressed);
    assert_eq!(replayed.key, (start.run_id.clone(), start.attempt));
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at
        }
    );
    assert!(
        driver
            .attempt_store
            .unacknowledged(10, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn failed_ack_write_does_not_report_progress() {
    use switchboard_machine_core_store::{
        PendingScheduleAttempt, PendingScheduleCursor, PendingSchedulePage,
    };
    struct FailAckStore;
    impl ScheduleAttemptStorePort for FailAckStore {
        fn admit<'call>(
            &'call self,
            _: &'call StartScheduleRun,
            _: bool,
            _: Timestamp,
        ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
            Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
        }
        fn record<'call>(
            &'call self,
            _: &'call ScheduleRunId,
            _: StartAttempt,
            _: &'call ScheduleRunOutcome,
            _: Timestamp,
        ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
            Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
        }
        fn mark_acknowledged<'call>(
            &'call self,
            _: &'call ScheduleRunId,
            _: StartAttempt,
            _: usize,
            _: Timestamp,
        ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
            Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
        }
        fn pending_for<'call>(
            &'call self,
            _: &'call ScheduleRunId,
            _: StartAttempt,
        ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>>
        {
            Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
        }
        fn unacknowledged<'call>(
            &'call self,
            _: usize,
            _: Option<&'call PendingScheduleCursor>,
        ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
            Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
        }
        fn prune(&self, _: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
            Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
        }
    }
    let start = scheduled_start(92);
    let clock = router_clock::ManualClock::new(start.due_at);
    let (outbound, _rx) = wire(None);
    let (sent_all, progressed) = deliver_pending_list(
        outbound.as_ref(),
        &FailAckStore,
        &clock,
        &start.run_id,
        start.attempt,
        0,
        vec![ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at,
        }],
    )
    .await;
    assert!(sent_all);
    assert!(
        !progressed,
        "failed mark_acknowledged must not count as progress"
    );
}
