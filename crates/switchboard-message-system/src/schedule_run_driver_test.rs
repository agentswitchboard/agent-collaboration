#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use central_link_protocol::schedule_rpc::start_schedule_run_envelope;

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
fn retries_a_temporary_loss_and_stops_on_every_checked_report_disposition() {
    use central_link_protocol::schedule_rpc::{ScheduleRunReportKind, ScheduleRunReportReply};
    assert!(retry_report(CentralWorkOutcome::AnswerLost(
        CallEnding::TransportLost
    )));
    assert!(retry_report(CentralWorkOutcome::NotReached(
        CallNotReached::Ended(CallEnding::Deadline)
    )));
    assert!(!retry_report(CentralWorkOutcome::RefusedByCentral(
        LinkCallRefusal::NotPermitted
    )));
    for result in [
        ScheduleRunReportResult::Recorded {},
        ScheduleRunReportResult::AlreadyRecorded {},
        ScheduleRunReportResult::StaleAttempt {},
        ScheduleRunReportResult::UnknownRun {},
    ] {
        assert!(!retry_report(CentralWorkOutcome::Answered(
            ScheduleRunReportReply {
                run_id: RUN.to_owned().try_into().unwrap(),
                attempt: StartAttempt::AT_MARK,
                report_kind: ScheduleRunReportKind::TurnAccepted,
                result,
            }
        )));
    }
}

fn scheduled_start(ordinal: u16) -> StartScheduleRun {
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

struct Executor {
    invocations: std::sync::atomic::AtomicUsize,
    finish: Option<tokio::sync::Mutex<Option<oneshot::Receiver<()>>>>,
    hold_observation: bool,
    silent: bool,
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

use tokio::sync::oneshot;

struct Wire {
    arrived: mpsc::UnboundedSender<ScheduleRunOutcome>,
    hold_acceptance: tokio::sync::Mutex<Option<oneshot::Receiver<()>>>,
    acknowledge: bool,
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

fn wire(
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

async fn reopened_driver(
    path: &std::path::Path,
    executor: Arc<Executor>,
    clock: Arc<router_clock::ManualClock>,
) -> AttemptDriver {
    let store = switchboard_machine_core_store::ScheduleAttemptStore::open(path)
        .await
        .unwrap();
    AttemptDriver::new(executor, clock, Arc::new(tokio::sync::Mutex::new(store)))
}

fn executor() -> Arc<Executor> {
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
        tokio::join!(first.jobs.next(), first.report_tasks.next());
    }
    let mut second = reopened_driver(&path, executor.clone(), clock.clone()).await;
    let admission = second.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Replay(_)));
    let (restored, mut received) = wire(None);
    second.dispatch(start.clone(), admission, restored);
    assert_eq!(
        second.report_tasks.next().await,
        Some((start.run_id.clone(), start.attempt))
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
        assert_eq!(driver.jobs.next().await, Some(()));
        released.send(()).unwrap();
    };
    let reporting = async {
        assert_eq!(
            driver.report_tasks.next().await,
            Some((start.run_id.clone(), start.attempt))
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
        // Wait for the real SQLite owner to retain the terminal outcome before advancing.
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
    assert!(matches!(replay, StartAdmission::Replay(outcomes) if outcomes.is_empty()));

    let observe = async { while driver.jobs.next().await.is_some() {} };
    let send = async { while driver.report_tasks.next().await.is_some() {} };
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
            assert_eq!(driver.jobs.next().await, Some(()));
        },
        async {
            assert_eq!(driver.report_tasks.next().await, Some(ninth_key));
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
async fn restart_resumes_unacknowledged_terminal_outcome_without_start_reoffer() {
    use switchboard_machine_core_store::{
        MACHINE_LOCAL_DATABASE, ScheduleAttemptClaim, ScheduleAttemptStore,
    };
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(41);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    {
        let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
        let claimed = store
            .admit_and_claim(&start.run_id, start.attempt, start.due_at)
            .await;
        assert_eq!(claimed.unwrap(), ScheduleAttemptClaim::Execute);
        let accepted = ScheduleRunOutcome::TurnAccepted {
            accepted_at: start.due_at,
        };
        store
            .record_outcome(&start.run_id, start.attempt, &accepted, start.due_at)
            .await
            .unwrap();
        // Central already recorded TurnAccepted, so it will never reoffer StartScheduleRun.
        store
            .mark_acknowledged(&start.run_id, start.attempt, 1, start.due_at)
            .await
            .unwrap();
        // Mac persisted TurnFinished before restarting, without Central acknowledging it.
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
    let completed = reopened.report_tasks.next().await;
    assert_eq!(completed, Some((start.run_id.clone(), start.attempt)));
    reopened.finish_report_task(&completed.unwrap());
    assert_eq!(
        received.try_recv().unwrap(),
        ScheduleRunOutcome::TurnFinished {}
    );
    assert!(received.try_recv().is_err());
    assert!(
        reopened
            .attempt_store
            .unacknowledged(10)
            .await
            .unwrap()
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
async fn saturated_report_tasks_immediately_refuse_unclaimed_starts_with_capacity_full() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let claimed = scheduled_start(50);
    let clock = Arc::new(router_clock::ManualClock::new(claimed.due_at));
    let mut driver = reopened_driver(&path, executor(), clock.clone()).await;
    assert!(matches!(
        driver.admit(&claimed).await.unwrap(),
        StartAdmission::Execute
    ));
    // Saturate report_tasks at MAX_REPORT_TASKS while execution slots remain idle.
    for ordinal in 0..MAX_REPORT_TASKS {
        let pending = scheduled_start(100 + u16::try_from(ordinal).unwrap());
        let key = (pending.run_id, pending.attempt);
        driver.active_reports.insert(key.clone());
        driver.report_tasks.push(Box::pin(async move {
            std::future::pending::<()>().await;
            key
        }));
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

struct SlowRecordStore {
    inner: Arc<dyn ScheduleAttemptStorePort>,
    hold_first_record: tokio::sync::Mutex<Option<oneshot::Receiver<()>>>,
}

impl ScheduleAttemptStorePort for SlowRecordStore {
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
        start: &'call StartScheduleRun,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            if let Some(gate) = self.hold_first_record.lock().await.take() {
                let _ = gate.await;
            }
            self.inner.record(start, outcome, now).await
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

    fn unacknowledged(
        &self,
        limit: usize,
    ) -> BoxFuture<
        '_,
        Result<
            Vec<switchboard_machine_core_store::PendingScheduleAttempt>,
            ScheduleAttemptStoreError,
        >,
    > {
        self.inner.unacknowledged(limit)
    }

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        self.inner.prune(now)
    }
}

#[tokio::test]
async fn slow_sqlite_write_does_not_hide_an_on_time_completion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join(switchboard_machine_core_store::MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(61);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let real_store = Arc::new(tokio::sync::Mutex::new(
        switchboard_machine_core_store::ScheduleAttemptStore::open(&path)
            .await
            .unwrap(),
    ));
    let (release_sqlite, held_sqlite) = oneshot::channel();
    let slow_store = Arc::new(SlowRecordStore {
        inner: real_store,
        hold_first_record: tokio::sync::Mutex::new(Some(held_sqlite)),
    });
    let executor = Arc::new(Executor {
        invocations: 0.into(),
        finish: None,
        hold_observation: false,
        silent: false,
    });
    let mut driver = AttemptDriver::new(executor, clock.clone(), slow_store);
    let admission = driver.admit(&start).await.unwrap();
    assert!(matches!(admission, StartAdmission::Execute));
    let (outbound, mut received) = wire(None);
    let key = (start.run_id.clone(), start.attempt);
    driver.dispatch(start.clone(), admission, outbound);

    // Observer finishes reading BOTH TurnAccepted and TurnFinished even while SQLite is blocked.
    let (observed_done, observed_wait) = oneshot::channel();
    tokio::join!(
        async {
            assert_eq!(driver.jobs.next().await, Some(()));
            observed_done.send(()).unwrap();
        },
        async {
            assert_eq!(driver.report_tasks.next().await, Some(key));
        },
        async {
            observed_wait.await.unwrap();
            // Advance past the 1-second observation timeout BEFORE unblocking the slow SQLite write.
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
