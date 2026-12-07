use super::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, ConstraintKind, CorruptReason, GuardedStatement, RowExpectation,
    StatementBatch, StoreFailure,
};

async fn execute(f: &Fixture, sql: &'static str, args: Vec<SqlValue>) {
    let runtime = f.host.central(&f.caller.organization_id).await;
    let result = runtime
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement { sql, args },
                expect: RowExpectation::Any,
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(result, BatchOutcome::Applied { .. }));
}

#[tokio::test]
async fn invalid_open_window_fails_alone_at_its_due_time_without_queue_or_cursor_change() {
    for (sql, expected_column) in [
        (
            "UPDATE mail_notification_windows SET due_at='not-a-timestamp' WHERE recipient_actor=?",
            "mail_notification_windows.due_at",
        ),
        (
            "UPDATE mail_notification_windows SET due_at='2026-11-13T12:05:00Z' WHERE recipient_actor=?",
            "mail_notification_windows.due_at",
        ),
        (
            "UPDATE mail_notification_windows SET recipient_actor='invalid-uuid' WHERE recipient_actor=?",
            "mail_notification_windows.recipient_actor",
        ),
    ] {
        let f = Fixture::new().await;
        let area = f.area(7500).await;
        let thread = f.thread(7501, area).await;
        let (_, actor) = joined_observer(&f, &thread).await;
        created(f.call(7502, post(&thread, vec![])).await);
        let runtime = f.host.central(&f.caller.organization_id).await;
        let window = runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?",
                args: vec![text(&actor)],
            })
            .await
            .unwrap()
            .rows[0][0]
            .clone();
        let due = match &runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
                args: vec![window.clone()],
            })
            .await
            .unwrap()
            .rows[0][0]
        {
            SqlValue::Integer(due) => due.get(),
            other => panic!("due entry {other:?}"),
        };
        let read = || Statement {
            sql: "SELECT (SELECT drained_through_position FROM mail_workspace_drains WHERE workspace_id=?),(SELECT COUNT(*) FROM mail_notification_windows WHERE window_id=?),(SELECT COUNT(*) FROM mail_notification_window_items WHERE window_id=?)",
            args: vec![text(&f.workspace), window.clone(), window.clone()],
        };
        let before = runtime.statement_host().read(read()).await.unwrap();
        assert_eq!(before.rows[0][1], SqlValue::Integer(1.try_into().unwrap()));
        assert_eq!(before.rows[0][2], SqlValue::Integer(1.try_into().unwrap()));
        let prior_alarm: Option<i64> = runtime.control("raw-alarm-time", &()).await.unwrap();
        assert!(prior_alarm.is_some());
        execute(&f, sql, vec![text(&actor)]).await;
        f.clock.0.store(due, Ordering::SeqCst);
        // Isolation: the damaged window fails alone at its own due time with no
        // window, queue or cursor change; the real alarm handler succeeds and
        // re-arms at the window's own retry mark.
        runtime.after_event().await.unwrap();
        assert_eq!(
            runtime.statement_host().read(read()).await.unwrap().rows,
            before.rows
        );
        let receipt: Option<super::super::workerd_host::AlarmReceipt> =
            runtime.control("raw-alarm-status", &()).await.unwrap();
        let receipt = receipt.unwrap();
        assert!(matches!(
            receipt.result,
            super::super::workerd_host::AlarmReceiptResult::Applied { .. }
        ));
        assert_eq!(receipt.alarm_after, Some(due + 300_000));
        let record = runtime.statement_host().read(Statement { sql: "SELECT state,failure_count,last_failure,last_failure_detail FROM engine_work_attempts WHERE machine_kind='notice_window' AND subject_key=?", args: vec![window.clone()] }).await.unwrap();
        assert_eq!(
            &record.rows[0][..3],
            &[
                text("failing"),
                SqlValue::Integer(1.try_into().unwrap()),
                text("corrupt_row")
            ]
        );
        assert!(
            matches!(&record.rows[0][3], SqlValue::Text(detail) if detail.contains(expected_column))
        );
        let recipient = runtime.statement_host().read(Statement { sql: "SELECT COUNT(*) FROM mail_messages WHERE recipient_actor=? AND message_kind='notice'", args: vec![text(actor)] }).await.unwrap();
        assert_eq!(
            recipient.rows,
            vec![vec![SqlValue::Integer(0.try_into().unwrap())]]
        );
        f.host.close().await;
    }
}

#[tokio::test]
async fn later_drain_statement_failure_rolls_back_notices_windows_and_cursor_then_retries_once() {
    let f = Fixture::new().await;
    let area = f.area(7510).await;
    let thread = f.thread(7511, area).await;
    let (_, observer) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(&f.caller.organization_id).await;
    // Addressing the author adds a second recipient while the observer remains in the same batch window.
    let actors = runtime
        .statement_host()
        .read(Statement {
            sql: collaboration_central_conformance::canonical_actor_readback!(
                "SELECT actor_identity_id,identity FROM canonical_actors"
            ),
            args: vec![],
        })
        .await
        .unwrap();
    let author: m::ActorIdentityId = actors
        .rows
        .iter()
        .find_map(|row| match (&row[0], &row[1]) {
            (SqlValue::Text(id), SqlValue::Text(identity)) if identity.contains("test-session") => {
                Some(id.parse().unwrap())
            }
            _ => None,
        })
        .unwrap();
    let prior = runtime
        .statement_host()
        .read(Statement {
            sql: "SELECT drained_through_position,(SELECT COUNT(*) FROM mail_messages WHERE source_thread_id=? AND message_kind='notice'),(SELECT COUNT(*) FROM mail_notification_windows WHERE window_id IN (SELECT window_id FROM mail_notification_window_items WHERE thread_id=?)),(SELECT COUNT(*) FROM mail_notification_window_items) FROM mail_workspace_drains WHERE workspace_id=?",
            args: vec![text(&thread), text(&thread), text(&f.workspace)],
        })
        .await
        .unwrap();
    assert_eq!(
        &prior.rows[0][1..],
        &[
            SqlValue::Integer(0.try_into().unwrap()),
            SqlValue::Integer(1.try_into().unwrap()),
            SqlValue::Integer(1.try_into().unwrap())
        ]
    );
    let pause = serde_json::json!({"workspace":f.workspace,"point":"afterStoreApplied"});
    let _: bool = runtime.control("hold", &pause).await.unwrap();
    let pending = tokio::spawn({
        let runtime = runtime.clone();
        let caller = fresh_auth(&f.host, &f.caller);
        let workspace = f.workspace.clone();
        let operation = post(
            &thread,
            vec![m::Addressee::Actor {
                actor_identity_id: author.clone(),
            }],
        );
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(7512)),
                        workspace_id: Some(workspace),
                        operation,
                    },
                )
                .await
        }
    });
    let _: bool = runtime.control("until-held", &pause).await.unwrap();
    let reset: std::result::Result<bool, _> = runtime.control("crash", &()).await;
    assert!(reset.is_err());
    pending.abort();
    let _ = pending.await;
    execute(&f, "CREATE TRIGGER reject_drain_cursor BEFORE UPDATE ON mail_workspace_drains WHEN NEW.drained_through_position != OLD.drained_through_position BEGIN SELECT RAISE(ABORT,'reject drain cursor'); END", vec![]).await;
    assert!(matches!(
        runtime.drain_workspace(&f.workspace).await,
        Err(StoreFailure::Unavailable)
    ));
    let after_failure = runtime.statement_host().read(Statement { sql: "SELECT drained_through_position,drain_due_at,(SELECT COUNT(*) FROM mail_messages WHERE source_thread_id=? AND message_kind='notice'),(SELECT COUNT(*) FROM mail_notification_windows WHERE window_id IN (SELECT window_id FROM mail_notification_window_items WHERE thread_id=?)),(SELECT COUNT(*) FROM mail_notification_window_items) FROM mail_workspace_drains WHERE workspace_id=?", args: vec![text(&thread), text(&thread), text(&f.workspace)] }).await.unwrap();
    assert_eq!(after_failure.rows[0][0], prior.rows[0][0]);
    assert!(matches!(&after_failure.rows[0][1], SqlValue::Text(_)));
    assert_eq!(&after_failure.rows[0][2..], &prior.rows[0][1..]);
    execute(&f, "DROP TRIGGER reject_drain_cursor", vec![]).await;
    let result = runtime.drain_workspace(&f.workspace).await.unwrap();
    assert_eq!(result.notices_queued, 0);
    assert_eq!(result.window_items_added, 2);
    let again = runtime.drain_workspace(&f.workspace).await.unwrap();
    assert_eq!(again.notices_queued, 0);
    assert_eq!(again.window_items_added, 0);
    let after_retry = runtime.statement_host().read(Statement { sql: "SELECT drained_through_position,drain_due_at,(SELECT COUNT(*) FROM mail_messages WHERE source_thread_id=? AND recipient_actor=? AND message_kind='notice'),(SELECT COUNT(*) FROM mail_notification_windows WHERE window_id IN (SELECT window_id FROM mail_notification_window_items WHERE thread_id=?) AND recipient_actor=?),(SELECT COUNT(*) FROM mail_notification_window_items) FROM mail_workspace_drains WHERE workspace_id=?", args: vec![text(&thread), text(&author), text(&thread), text(&observer), text(&f.workspace)] }).await.unwrap();
    assert_ne!(after_retry.rows[0][0], prior.rows[0][0]);
    assert_eq!(after_retry.rows[0][1], SqlValue::Null);
    assert_eq!(
        &after_retry.rows[0][2..],
        &[
            SqlValue::Integer(0.try_into().unwrap()),
            SqlValue::Integer(1.try_into().unwrap()),
            SqlValue::Integer(3.try_into().unwrap())
        ]
    );
    let pair = runtime.read(Statement {
        sql: "SELECT window_id,workspace_id,change_id FROM mail_notification_window_items ORDER BY window_id,workspace_id,change_id LIMIT 1",
        args: vec![],
    }).await.unwrap();
    assert_eq!(pair.rows.len(), 1);
    let fresh_key = id::<m::WorkspaceId>(7513);
    let existing = runtime
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_notification_window_items WHERE window_item_id=?",
            args: vec![text(&fresh_key)],
        })
        .await
        .unwrap();
    assert_eq!(
        existing.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]]
    );
    let duplicate = runtime.statement_host().run_batch(StatementBatch { statements: vec![GuardedStatement { statement: Statement {
        sql: "INSERT INTO mail_notification_window_items(window_item_id,window_id,workspace_id,thread_id,change_id,created_at,updated_at) SELECT ?,window_id,workspace_id,thread_id,change_id,created_at,updated_at FROM mail_notification_window_items WHERE window_id=? AND workspace_id=? AND change_id=?", args: vec![text(fresh_key), pair.rows[0][0].clone(), pair.rows[0][1].clone(), pair.rows[0][2].clone()],
    }, expect: RowExpectation::Exactly(1) }], alarm: AlarmUpdate::Unchanged }).await;
    assert!(
        matches!(
            duplicate,
            Ok(BatchOutcome::ConstraintViolated {
                index: 0,
                kind: ConstraintKind::Unique
            })
        ),
        "pair-index probe must refuse the duplicate: {duplicate:?}"
    );
    f.host.close().await;
}

#[tokio::test]
async fn corrupt_existing_notice_body_stops_drain_before_cursor_or_new_effects() {
    let f = Fixture::new().await;
    let area = f.area(7520).await;
    let thread = f.thread(7521, area).await;
    let (_, recipient) = joined_observer(&f, &thread).await;
    created(
        f.call(
            7522,
            post(
                &thread,
                vec![m::Addressee::Actor {
                    actor_identity_id: recipient.clone(),
                }],
            ),
        )
        .await,
    );
    let runtime = f.host.central(&f.caller.organization_id).await;
    f.clock.0.fetch_add(900_000, Ordering::SeqCst);
    runtime.after_event().await.unwrap();
    let before = runtime.statement_host().read(Statement { sql: "SELECT drained_through_position,(SELECT COUNT(*) FROM mail_messages WHERE source_thread_id=? AND message_kind='notice') FROM mail_workspace_drains WHERE workspace_id=?", args: vec![text(&thread), text(&f.workspace)] }).await.unwrap();
    assert_eq!(before.rows[0][1], SqlValue::Integer(2.try_into().unwrap()));
    execute(
        &f,
        "UPDATE mail_messages SET body='not-json' WHERE source_thread_id=? AND message_kind='notice'",
        vec![text(&thread)],
    )
    .await;
    let pause = serde_json::json!({"workspace":f.workspace,"point":"afterStoreApplied"});
    let _: bool = runtime.control("hold", &pause).await.unwrap();
    let pending = tokio::spawn({
        let runtime = runtime.clone();
        let caller = fresh_auth(&f.host, &f.caller);
        let workspace = f.workspace.clone();
        let operation = post(
            &thread,
            vec![m::Addressee::Actor {
                actor_identity_id: recipient.clone(),
            }],
        );
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(7523)),
                        workspace_id: Some(workspace),
                        operation,
                    },
                )
                .await
        }
    });
    let _: bool = runtime.control("until-held", &pause).await.unwrap();
    let reset: std::result::Result<bool, _> = runtime.control("crash", &()).await;
    assert!(reset.is_err());
    pending.abort();
    let _ = pending.await;
    let error = runtime.drain_workspace(&f.workspace).await.unwrap_err();
    assert!(
        matches!(error, StoreFailure::Corrupt { reason: CorruptReason::BadValue { column } } if column == "mail_messages.body")
    );
    let after = runtime.statement_host().read(Statement { sql: "SELECT drained_through_position,(SELECT COUNT(*) FROM mail_messages WHERE source_thread_id=? AND message_kind='notice'),drain_due_at FROM mail_workspace_drains WHERE workspace_id=?", args: vec![text(&thread), text(&f.workspace)] }).await.unwrap();
    assert_eq!(&after.rows[0][..2], &before.rows[0][..]);
    assert!(matches!(&after.rows[0][2], SqlValue::Text(_)));
    f.host.close().await;
}

/// Moves organization authority next to the alarm ceiling and holds the clock at `edge`.
/// Provisioning on workerd runs a central request that must publish an alarm,
/// and no five-minute grid mark remains within a few seconds of the ceiling, so
/// authority relocates an hour earlier and the caller re-mints its token at the edge.
async fn relocate_below_the_ceiling(fixture: &mut Fixture, edge: i64) {
    fixture.clock.0.store(edge - 3_600_000, Ordering::SeqCst);
    fixture.caller = relocate_authority(&fixture.host, &fixture.caller).await;
    fixture.clock.0.store(edge, Ordering::SeqCst);
    fixture.caller = fresh_auth(&fixture.host, &fixture.caller);
}

#[tokio::test]
async fn workerd_workspace_drain_preset_validates_the_deadline_before_any_write() {
    let mut fixture = Fixture::new().await;
    let area = fixture.area(7540).await;
    let thread = fixture.thread(7541, area).await;
    let runtime = fixture.host.central(&fixture.caller.organization_id).await;
    let store = runtime.statement_host();
    let workspace = fixture.workspace.clone();
    let read_preset = || Statement {
        sql: "SELECT drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
        args: vec![text(&workspace)],
    };
    assert_eq!(
        store.read(read_preset()).await.unwrap().rows,
        [[SqlValue::Null]]
    );

    let maximum = collaboration_central_core::MAX_ALARM_UNIX_MILLIS;
    relocate_below_the_ceiling(&mut fixture, maximum - 5_001).await;
    let request = |number| m::WorkspaceRequest {
        request_id: Some(id(number)),
        workspace_id: Some(fixture.workspace.clone()),
        operation: post(&thread, vec![]),
    };
    let pause = serde_json::json!({"workspace":fixture.workspace,"point":"afterStoreApplied"});
    let _: bool = runtime.control("hold", &pause).await.unwrap();
    let accepted = tokio::spawn({
        let runtime = runtime.clone();
        let caller = fixture.caller.clone();
        let request = request(7542);
        async move { runtime.request(&caller, request).await }
    });
    let _: bool = runtime.control("until-held", &pause).await.unwrap();
    // The preset is the accepted post's deadline, one millisecond below the ceiling.
    assert_eq!(
        store.read(read_preset()).await.unwrap().rows,
        [[text("2262-04-11T23:47:16.853Z")]],
    );
    // Abandon the held request after its store applied, as Tokio aborts it.
    let reset: std::result::Result<bool, _> = runtime.control("crash", &()).await;
    assert!(reset.is_err());
    accepted.abort();
    let _ = accepted.await;

    execute(
        &fixture,
        "UPDATE mail_workspace_drains SET drain_due_at=NULL WHERE workspace_id=?",
        vec![text(&fixture.workspace)],
    )
    .await;
    fixture.clock.0.store(maximum - 1, Ordering::SeqCst);
    fixture.caller = fresh_auth(&fixture.host, &fixture.caller);
    let result = runtime.request(&fixture.caller, request(7543)).await;
    assert!(
        matches!(&result, Err(StoreFailure::Corrupt { reason: CorruptReason::BadValue { column } }) if column == "drain_due_at"),
        "the drain deadline above the ceiling is refused before any write: {result:?}"
    );
    assert_eq!(
        store.read(read_preset()).await.unwrap().rows,
        [[SqlValue::Null]]
    );
    let retained = runtime
        .inspect_workspace(
            &fixture.workspace,
            Statement {
                sql: "SELECT request_id FROM workspace_request_log WHERE request_id=?",
                args: vec![text(id::<m::RequestId>(7543))],
            },
        )
        .await
        .unwrap();
    assert!(retained.rows.is_empty());
    fixture.host.close().await;
}

#[tokio::test]
async fn workerd_cadence_retime_rejects_the_next_mark_above_the_ceiling() {
    use workspace_model::central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
    };

    let mut fixture = Fixture::new().await;
    let area = fixture.area(7600).await;
    let thread = fixture.thread(7601, area).await;
    let (observer, actor) = joined_observer(&fixture, &thread).await;
    created(fixture.call(7602, post(&thread, vec![])).await);
    let runtime = fixture.host.central(&fixture.caller.organization_id).await;
    let store = runtime.statement_host();
    let snapshot = || Statement {
        sql: collaboration_central_conformance::canonical_actor_readback!(
            "SELECT a.notice_cadence,w.due_at,w.updated_at,(SELECT COUNT(*) FROM runtime_request_log WHERE request_id=?1) FROM mail_notification_windows w JOIN canonical_actors a ON a.actor_identity_id=w.recipient_actor WHERE w.recipient_actor=?2"
        ),
        args: vec![text(id::<m::RequestId>(7604)), text(&actor)],
    };
    let operation = |number, cadence| CentralMailRequest {
        request_id: id(number),
        operation: CentralMailOperation::SetNoticeCadence { cadence },
    };
    let now = fixture.clock.0.load(Ordering::SeqCst);
    assert_eq!(
        fixture
            .host
            .request_central(&observer, operation(7603, m::NoticeCadence::M15))
            .await
            .unwrap(),
        CentralMailResult::Done(CentralMailAnswer::NoticeCadenceSet {
            cadence: m::NoticeCadence::M15
        }),
    );
    let before = store.read(snapshot()).await.unwrap();
    let expected =
        chrono::DateTime::from_timestamp((now.div_euclid(1_000).div_euclid(900) + 1) * 900, 0)
            .unwrap();
    assert_eq!(
        before.rows[0][1],
        text(expected.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    );

    relocate_below_the_ceiling(
        &mut fixture,
        collaboration_central_core::MAX_ALARM_UNIX_MILLIS - 30_000,
    )
    .await;
    let observer = fresh_auth(&fixture.host, &observer);
    let result = fixture
        .host
        .request_central(&observer, operation(7604, m::NoticeCadence::M55))
        .await;
    assert!(
        matches!(&result, Err(StoreFailure::Corrupt { reason: CorruptReason::BadValue { column } }) if column == "mail_notification_windows.due_at"),
        "the retimed window above the ceiling is refused before any write: {result:?}"
    );
    assert_eq!(store.read(snapshot()).await.unwrap(), before);
    fixture.host.close().await;
}
