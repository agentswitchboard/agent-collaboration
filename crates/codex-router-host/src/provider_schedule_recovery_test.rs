use super::{
    CompositeScheduleAdapter, CompositeScheduledPromptRunner, ScheduleRunExecutionPort,
    ScheduleRunFuture, ScheduleRunOutcome, ScheduleRunReporter,
};
use switchboard_message_system::schedule_run_port::AcceptedAttemptRecovery;

struct Capture(std::sync::Mutex<Vec<ScheduleRunOutcome>>);
impl ScheduleRunReporter for Capture {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(outcome);
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn acknowledged_acp_and_legacy_attempts_without_turn_ids_fail_on_restart() {
    let adapter = CompositeScheduleAdapter(CompositeScheduledPromptRunner::new(Vec::new()));
    for endpoint_id in [Some("cursor-local".to_owned()), None] {
        let capture = Capture(Default::default());
        adapter
            .recover_accepted_run(
                AcceptedAttemptRecovery {
                    run_session_id: None,
                    run_id: "01960000-0000-7000-8000-000000000001"
                        .to_owned()
                        .try_into()
                        .unwrap(),
                    attempt: 1.try_into().unwrap(),
                    acknowledged: true,
                    accepted_at: "2030-01-01T10:00:00Z".parse().unwrap(),
                    session_id: endpoint_id.as_ref().map(|_| "session".to_owned()),
                    endpoint_id,
                    turn_id: None,
                    deadline_at_ms: None,
                },
                &capture,
            )
            .await;
        assert_eq!(
            capture.0.into_inner().unwrap(),
            vec![ScheduleRunOutcome::TurnFailed {
                run_session_id: None,
                summary: "Router restarted while the scheduled turn was running"
                    .to_owned()
                    .try_into()
                    .unwrap()
            }]
        );
    }
}
