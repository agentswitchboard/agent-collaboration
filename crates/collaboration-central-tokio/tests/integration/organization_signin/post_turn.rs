use super::support::{A, DIGEST, Fixture, PROVISION, Result, provision_body, signed};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_runtime::PausePoint;
use serde_json::json;

#[expect(
    clippy::panic_in_result_fn,
    reason = "A missing pause or a changed HTTP reply fails the test."
)]
#[tokio::test]
async fn reached_stamp_calls_keep_their_wire_answers_when_post_turn_publication_fails() -> Result {
    let fixture = Fixture::new().await?;
    let owner = fixture.runtime(A).await?;
    let runtime = owner.runtime();
    let first = signed::stamp(A, signed::NOW_SECONDS)?;
    let unrelated = signed::first_statement(A, signed::NOW_SECONDS, 1)?;
    let stale = signed::renewal(A, &unrelated, signed::NOW_SECONDS, 2)?;
    let provision = provision_body(A, &first);
    let digest_bytes = format!(
        r#"{{"digest":"{}","expiresAt":{},"signingKeyId":"stamp-a"}}"#,
        signed::digest(&first),
        signed::NOW_SECONDS - 60 + signed::LIFETIME_SECONDS,
    );
    // Work due in an hour: each reply must see that an alarm covers it.
    let seeded = runtime
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
                          VALUES ('019f0000-0000-7000-8000-00000000d253','wake_timer','item','019f0000-0000-7000-8000-00000000d254',?1,?1,?1,'2026-01-01T00:00:00.000Z','2026-01-01T00:00:00.000Z')",
                    args: vec![SqlValue::Integer(((signed::NOW_SECONDS + 3_600) * 1_000).try_into()?)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    assert!(matches!(seeded, BatchOutcome::Applied { .. }), "{seeded:?}");
    for (path, body, status, bytes) in [
        (
            PROVISION,
            provision.clone(),
            200,
            br#"{"result":"provisioned"}"#.as_slice(),
        ),
        (
            PROVISION,
            provision,
            200,
            br#"{"result":"provisioned"}"#.as_slice(),
        ),
        (
            DIGEST,
            json!({"organizationId": A}),
            200,
            digest_bytes.as_bytes(),
        ),
        (PROVISION, provision_body(A, &stale), 409, b""),
    ] {
        let attempts = runtime.completion_attempts();
        let entries = runtime.engine_completion_entries();
        let mut held = runtime
            .pause_points()
            .hold_central(PausePoint::EngineCompletionEntered);
        let reply = fixture.post(path, &body);
        tokio::pin!(reply);
        tokio::select! {
            () = held.until_held() => {}
            received = &mut reply => panic!("primary reply escaped the post-turn hook: {:?}", received.map(|reply| reply.status)),
        }

        assert!(runtime.try_central_turn().is_some());
        assert_eq!(runtime.completion_attempts(), attempts + 1);
        let retained = fixture.snapshot().await?;
        assert_eq!((retained.0.len(), retained.1.len()), (1, 1));
        // Without its alarm the reply has to publish one, and that publication fails.
        runtime.statement_host().drop_published_alarm();
        runtime
            .statement_host()
            .fail_next_alarm_batch(StoreFailure::Unavailable);
        assert!(runtime.statement_host().alarm_batch_fault_pending());
        held.release();

        let reply = reply.await?;
        assert_eq!((reply.status, reply.body.as_slice()), (status, bytes));
        assert_eq!(runtime.engine_completion_entries(), entries + 1);
        assert!(!runtime.statement_host().alarm_batch_fault_pending());
        assert!(
            runtime
                .statement_host()
                .failed_alarm_publication_at()
                .is_some()
        );
        assert_eq!(fixture.snapshot().await?, retained);
    }
    fixture.close().await
}
