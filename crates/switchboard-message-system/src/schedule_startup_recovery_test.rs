use super::{
    AcceptedAttemptRecovery, Arc, AttemptDriver, ScheduleRunFuture, ScheduleRunOutcome,
    ScheduleRunReporter, StartScheduleRun,
};
use crate::schedule_run_driver::tests::{drain_driver, fixed_reporter, scheduled_start, wire};
use crate::schedule_run_port::ScheduleRunExecutionPort;
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, ScheduleAttemptStore};
use tokio::sync::Mutex;

struct ScheduledPeer;
impl ScheduleRunExecutionPort for ScheduledPeer {
    fn execute<'a>(
        &'a self,
        start: StartScheduleRun,
        reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        Box::pin(async move {
            reporter.observe_target("codex-local".to_owned(), Some("matching-turn".to_owned()));
            reporter
                .report(ScheduleRunOutcome::TurnAccepted {
                    run_session_id: None,
                    accepted_at: start.due_at,
                })
                .await;
        })
    }
    fn recover_accepted_run<'a>(
        &'a self,
        attempt: AcceptedAttemptRecovery,
        reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        assert!(attempt.acknowledged);
        assert_eq!(attempt.turn_id.as_deref(), Some("matching-turn"));
        reporter.report(ScheduleRunOutcome::finished())
    }
}

#[tokio::test]
async fn restart_of_acknowledged_attempt_reports_only_the_missing_terminal() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(MACHINE_LOCAL_DATABASE);
    let start = scheduled_start(37);
    let clock = Arc::new(router_clock::ManualClock::new(start.due_at));
    let (wire, mut received) = wire(None);
    let report = fixed_reporter(wire);
    {
        let store = ScheduleAttemptStore::open(&path).await.unwrap();
        let mut driver = AttemptDriver::new(
            Arc::new(ScheduledPeer),
            clock.clone(),
            Arc::new(Mutex::new(store)),
        );
        let admission = driver.admit(&start).await.unwrap();
        driver.dispatch(start.clone(), admission, &report);
        drain_driver(&mut driver, &report).await;
        assert_eq!(
            received.try_recv().unwrap(),
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at: start.due_at
            }
        );
    }
    let store = ScheduleAttemptStore::open(&path).await.unwrap();
    let mut driver =
        AttemptDriver::new(Arc::new(ScheduledPeer), clock, Arc::new(Mutex::new(store)));
    let rows = driver
        .attempt_store
        .accepted_without_terminal()
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].deadline_at_ms,
        Some(start.due_at.timestamp_millis() + 1000)
    );
    assert_eq!(
        rows[0].session_id.as_deref(),
        Some(start.session_id.as_str())
    );
    assert_eq!(rows[0].endpoint_id.as_deref(), Some("codex-local"));
    driver.recover(rows);
    drain_driver(&mut driver, &report).await;
    assert_eq!(received.try_recv().unwrap(), ScheduleRunOutcome::finished());
    assert!(received.try_recv().is_err());
    assert!(
        driver
            .attempt_store
            .accepted_without_terminal()
            .await
            .unwrap()
            .is_empty()
    );
}
