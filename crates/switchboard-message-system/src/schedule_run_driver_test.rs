#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use crate::schedule_run_reporter::{ReportDisposition, classify_report};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome};
use central_link_protocol::schedule_rpc::{ScheduleRunReportResult, start_schedule_run_envelope};
use tokio::sync::oneshot;

#[path = "schedule_run_driver_resume_test.rs"]
mod resume;

const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000001";
const MACHINE: &str = "019a0000-0000-7000-8000-000000000002";
const OTHER_MACHINE: &str = "019a0000-0000-7000-8000-000000000003";
const RUN: &str = "019a0000-0000-7000-8000-000000000004";
const SCHEDULE: &str = "019a0000-0000-7000-8000-000000000005";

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
    // Interrupted or lapsed links MUST defer without advancing acknowledged_count.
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
        let (lost, _discarded) = wire(None);
        first.dispatch(start.clone(), admission, lost);
        tokio::join!(first.jobs.join_next(), first.report_tasks.join_next());
    }
    let mut second = reopened_driver(&path, executor.clone(), clock.clone()).await;
    let admission = second.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Replay(_)));
    let (restored, mut received) = wire(None);
    second.dispatch(start.clone(), admission, restored);
    assert_eq!(
        second.report_tasks.join_next().await.unwrap().unwrap().0,
        (start.run_id.clone(), start.attempt)
    );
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
    second.dispatch(start, admission, wire(None).0);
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
    driver.dispatch(start.clone(), policy, outbound);
    let (released, slot) = oneshot::channel();
    let run = async {
        assert!(driver.jobs.join_next().await.unwrap().is_ok());
        released.send(()).unwrap();
    };
    let reporting = async {
        assert_eq!(
            driver.report_tasks.join_next().await.unwrap().unwrap().0,
            (start.run_id.clone(), start.attempt)
        );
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
            let replay = driver
                .attempt_store
                .admit(&start, false, clock.utc_now())
                .await
                .unwrap();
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
    tokio::join!(run, reporting, scenario);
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
    for ordinal in 31..39 {
        let start = scheduled_start(ordinal);
        let admission = driver.admit(&start).await.unwrap();
        driver.dispatch(start, admission, outbound.clone());
    }
    let ninth = scheduled_start(39);
    assert!(matches!(
        driver.admit(&ninth).await.unwrap(),
        StartAdmission::Full
    ));
    let replay = driver.admit(&first).await.unwrap();
    assert!(matches!(replay, StartAdmission::Replay(_)));

    let observe = async { while driver.jobs.join_next().await.is_some() {} };
    let send = async { while driver.report_tasks.join_next().await.is_some() {} };
    let release = async {
        for _ in 0..8 {
            assert!(matches!(
                reports.recv().await,
                Some(ScheduleRunOutcome::TurnAccepted { .. })
            ));
        }
        clock.advance(Duration::from_secs(1)).unwrap();
    };
    tokio::join!(observe, send, release);
    let admission = driver.admit(&ninth).await.unwrap();
    assert!(matches!(admission, StartAdmission::Execute));
    let ninth_key = (ninth.run_id.clone(), ninth.attempt);
    driver.dispatch(ninth, admission, outbound);
    tokio::join!(
        async {
            assert!(driver.jobs.join_next().await.unwrap().is_ok());
        },
        async {
            assert_eq!(
                driver.report_tasks.join_next().await.unwrap().unwrap().0,
                ninth_key
            );
        },
        async {
            assert!(matches!(
                reports.recv().await,
                Some(ScheduleRunOutcome::TurnAccepted { .. })
            ));
            clock.advance(Duration::from_secs(1)).unwrap();
        }
    );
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
    driver.dispatch(start.clone(), admission, outage_wire);

    assert!(matches!(
        outage_rx.recv().await,
        Some(ScheduleRunOutcome::TurnAccepted { .. })
    ));
    let (key, progressed) = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(!progressed);
    assert_eq!(key, (start.run_id.clone(), start.attempt));
    driver.finish_report_task(&key);
    assert!(
        !driver.jobs.is_empty(),
        "provider turn observer must still be active"
    );

    let (restored, mut received) = wire(None);
    let make_reporter = |_, _| restored.clone() as Arc<dyn OutboundDelivery>;
    driver.resume_unacknowledged(&make_reporter).await;
    let (replayed_key, replayed_ok) = driver.report_tasks.join_next().await.unwrap().unwrap();
    assert!(replayed_ok);
    assert_eq!(replayed_key, key);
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

struct ErrorStore {
    on_record: Option<mpsc::UnboundedSender<()>>,
}

impl ScheduleAttemptStorePort for ErrorStore {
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
        _: &'call StartScheduleRun,
        _: &'call ScheduleRunOutcome,
        _: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        if let Some(tx) = &self.on_record {
            let _ = tx.send(());
        }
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
    fn unacknowledged<'call>(
        &'call self,
        _: usize,
        _: Option<&'call switchboard_machine_core_store::PendingScheduleCursor>,
    ) -> BoxFuture<
        'call,
        Result<switchboard_machine_core_store::PendingSchedulePage, ScheduleAttemptStoreError>,
    > {
        Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
    }
    fn prune(&self, _: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        Box::pin(async { Err(ScheduleAttemptStoreError::Corrupt) })
    }
}

#[tokio::test]
async fn failed_ack_write_does_not_report_progress() {
    let start = scheduled_start(92);
    let clock = router_clock::ManualClock::new(start.due_at);
    let (outbound, _rx) = wire(None);
    let progressed = deliver_pending_list(
        outbound.as_ref(),
        &ErrorStore { on_record: None },
        &clock,
        &start.run_id,
        start.attempt,
        0,
        vec![ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at,
        }],
    )
    .await;
    assert!(
        !progressed,
        "failed mark_acknowledged must not count as progress"
    );
}

#[tokio::test]
async fn failed_terminal_persistence_after_delivery_exit_still_delivers_directly() {
    let start = scheduled_start(93);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let (obs_tx, obs_rx) = mpsc::channel(2);
    // Simulate original delivery task already exited by dropping the outgoing receiver.
    let (out_tx, out_rx) = mpsc::channel(2);
    drop(out_rx);
    let (fallback, mut received) = wire(None);
    let (attempt_tx, mut attempt_rx) = mpsc::unbounded_channel();
    obs_tx
        .send(ObservedOutcome {
            outcome: ScheduleRunOutcome::TurnFinished {},
            utc: start.due_at,
        })
        .await
        .unwrap();
    drop(obs_tx);

    let store = ErrorStore {
        on_record: Some(attempt_tx),
    };
    let persist = persist_outcomes(
        &store,
        clock.as_ref(),
        fallback.as_ref(),
        &start,
        obs_rx,
        out_tx,
    );
    let advance = async {
        for _ in 0..PERSIST_RETRIES {
            attempt_rx.recv().await.unwrap();
            tokio::task::yield_now().await;
            clock.advance(PERSIST_BACKOFF).unwrap();
        }
        attempt_rx.recv().await.unwrap();
    };
    tokio::join!(persist, advance);
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnFinished {}
    );
}
