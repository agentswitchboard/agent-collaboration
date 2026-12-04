use super::super::{Statement, support::*};
use central_storage::{
    AlarmUpdate, BatchOutcome, CorruptReason, GuardedStatement, RowExpectation, StatementBatch,
    StoreFailure,
};
use workspace_model::central_mail::{
    CentralMailAnswer as Answer, CentralMailOperation as Operation, CentralMailRequest,
    CentralMailResult as Result,
};

fn snapshot() -> Statement {
    Statement {
        sql: "SELECT (SELECT json_group_array(json_array(wake_id,due_at,state,created_at,updated_at)) FROM automation_wakes),(SELECT json_group_array(json_array(request_id,answer,created_at,updated_at)) FROM runtime_request_log),(SELECT COUNT(*) FROM mail_messages),(SELECT COUNT(*) FROM actor_identities)",
        args: vec![],
    }
}
fn request(fixture: &Fixture, due: workspace_model::Timestamp) -> CentralMailRequest {
    CentralMailRequest {
        request_id: id(1720),
        operation: Operation::SetWake {
            target: session(&fixture.caller),
            due_at: due,
            text: "repair".to_owned().try_into().unwrap(),
        },
    }
}
#[tokio::test]
async fn replay_rejects_convertible_stored_due_beyond_portable_ceiling_without_changes() {
    let fixture = Fixture::new().await;
    let runtime = fixture
        .host
        .central(fixture.caller.organization_id())
        .await
        .unwrap();
    let due = router_clock::RuntimeClock::utc_now(fixture.clock.as_ref())
        + chrono::Duration::seconds(300);
    let request = request(&fixture, due);
    let first = fixture
        .host
        .request_central(&fixture.caller, request.clone())
        .await
        .unwrap();
    assert!(matches!(first, Result::Done(Answer::WakeSet { .. })));
    let unsupported = chrono::DateTime::from_timestamp_millis(
        collaboration_central_core::MAX_ALARM_UNIX_MILLIS + 1000,
    )
    .unwrap();
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "UPDATE automation_wakes SET due_at=?",
                        args: vec![text(
                            unsupported.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                        )]
                    },
                    expect: RowExpectation::Exactly(1)
                }],
                alarm: AlarmUpdate::Unchanged
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let before = runtime
        .runtime()
        .statement_host()
        .read(snapshot())
        .await
        .unwrap()
        .rows;
    let alarm_before = runtime
        .runtime()
        .statement_host()
        .alarm()
        .map(|at| at.unix_millis());
    assert_eq!(alarm_before, Some(due.timestamp_millis()));
    // Embedded setup allowance: the fixture's setup claimed the due batch at T0, so
    // the held clock moves to T0 + 30 s before this event's due batch.
    fixture.set_utc(due - chrono::Duration::seconds(270)).await;
    // Isolation: the global preflight is gone, so the replay returns its stored
    // WakeSet answer; the beyond-ceiling wake counts as due now, so the alarm is
    // the next mark (here the same instant as the original due).
    assert_eq!(
        fixture.host.request_central(&fixture.caller, request).await,
        Ok(first)
    );
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .read(snapshot())
            .await
            .unwrap()
            .rows,
        before
    );
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .alarm()
            .map(|at| at.unix_millis()),
        alarm_before
    );
    fixture.host.close().await;
}

async fn repair_failure_after_cached_success(failure: StoreFailure) {
    let fixture = Fixture::new().await;
    let runtime = fixture
        .host
        .central(fixture.caller.organization_id())
        .await
        .unwrap();
    let due = router_clock::RuntimeClock::utc_now(fixture.clock.as_ref())
        + chrono::Duration::seconds(300);
    let request = request(&fixture, due);
    let first = fixture
        .host
        .request_central(&fixture.caller, request.clone())
        .await
        .unwrap();
    assert!(matches!(&first, Result::Done(Answer::WakeSet { due_at, .. }) if *due_at == due));
    let before = runtime
        .runtime()
        .statement_host()
        .read(snapshot())
        .await
        .unwrap()
        .rows;
    let alarm_before = runtime
        .runtime()
        .statement_host()
        .alarm()
        .map(|at| at.unix_millis());
    {
        runtime
            .runtime()
            .statement_host()
            .fail_next_alarm_batch(failure.clone());
        let expected = match &failure {
            StoreFailure::Unavailable | StoreFailure::AnswerLost => Ok(Result::OutcomeUnknown),
            error @ (StoreFailure::Corrupt { .. } | StoreFailure::AlarmUnpublishable { .. }) => {
                Err(error.clone())
            }
        };
        assert_eq!(
            fixture
                .host
                .request_central(&fixture.caller, request.clone())
                .await,
            expected
        );
        assert_eq!(
            runtime
                .runtime()
                .statement_host()
                .read(snapshot())
                .await
                .unwrap()
                .rows,
            before
        );
        assert_eq!(
            runtime
                .runtime()
                .statement_host()
                .alarm()
                .map(|at| at.unix_millis()),
            alarm_before
        );
        assert_eq!(
            fixture
                .host
                .request_central(&fixture.caller, request.clone())
                .await
                .unwrap(),
            first
        );
        assert_eq!(
            runtime
                .runtime()
                .statement_host()
                .read(snapshot())
                .await
                .unwrap()
                .rows,
            before
        );
        assert_eq!(
            runtime
                .runtime()
                .statement_host()
                .alarm()
                .map(|at| at.unix_millis()),
            alarm_before
        );
    }
    fixture.host.close().await;
}

#[tokio::test]
async fn unavailable_repair_after_cached_success_is_uncertain() {
    repair_failure_after_cached_success(StoreFailure::Unavailable).await;
}
#[tokio::test]
async fn answer_lost_repair_after_cached_success_is_uncertain() {
    repair_failure_after_cached_success(StoreFailure::AnswerLost).await;
}
#[tokio::test]
async fn corrupt_repair_after_cached_success_passes_through() {
    repair_failure_after_cached_success(StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "repair.fixture".to_owned(),
        },
    })
    .await;
}
