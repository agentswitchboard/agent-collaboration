use super::*;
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
            run_session_id: None,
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
