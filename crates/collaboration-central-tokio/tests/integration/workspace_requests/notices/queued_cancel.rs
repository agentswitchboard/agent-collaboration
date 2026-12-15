use super::*;
use router_clock::ClockInstant;
use std::time::Duration;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult, MessageBody,
    MessageSender,
};

#[tokio::test]
async fn leaving_cancels_the_fired_collated_notice_and_retains_direct_message() {
    let f = Fixture::new().await;
    let area = f.area(7400).await;
    let thread = f.thread(7401, area).await;
    let (observer, recipient) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let posted = f.call(7402, post(&thread, vec![])).await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { position, .. }) = posted.result
    else {
        panic!("post")
    };
    // Put the direct cutoff after this notice's 15-minute mark.
    f.advance(Duration::from_secs(1)).await;
    let sent = f
        .host
        .request_central(
            &f.caller,
            CentralMailRequest {
                request_id: id(7403),
                operation: CentralMailOperation::SendMessage {
                    to: session(&observer),
                    body: "Direct stays queued".to_owned().try_into().unwrap(),
                    delivery: workspace_model::central_mail::MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: "2100-01-01T00:00:00Z".parse().unwrap(),
                },
            },
        )
        .await
        .unwrap();
    let CentralMailResult::Done(CentralMailAnswer::Queued {
        message_id: direct_id,
    }) = sent
    else {
        panic!("direct mail")
    };
    let fired = runtime
        .runtime()
        .pause_points()
        .hold_central(PausePoint::AfterTimerCommit);
    f.clock
        .not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(900)))
        .await;
    f.advance(Duration::from_secs(899)).await;
    let fired = hold_until_notice_fired(runtime.runtime(), fired, &recipient, &thread).await;
    let rows = runtime.runtime().statement_host().read(Statement {
        sql: "SELECT message_id,state,sender,body FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice'",
        args: vec![text(&recipient), text(&thread)],
    }).await.unwrap();
    assert_eq!(rows.rows.len(), 1);
    let (SqlValue::Text(notice_id), SqlValue::Text(sender), SqlValue::Text(body)) =
        (&rows.rows[0][0], &rows.rows[0][2], &rows.rows[0][3])
    else {
        panic!("notice encoding")
    };
    assert_eq!(rows.rows[0][1], text("queued"));
    assert_eq!(
        serde_json::from_str::<MessageSender>(sender).unwrap(),
        MessageSender::Central
    );
    let MessageBody::Notice { items } = serde_json::from_str::<MessageBody>(body).unwrap() else {
        panic!("notice body")
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].position, position);
    let notice_id = notice_id.clone();
    let projected_mail = || Statement {
        sql: "SELECT work_kind, subject_key FROM engine_due_entries WHERE subject_key IN (?, ?) ORDER BY work_kind",
        args: vec![text(&notice_id), text(&direct_id)],
    };
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .read(projected_mail())
            .await
            .unwrap()
            .rows,
        [
            [text("direct_message"), text(&direct_id)],
            [text("system_message_expiry"), text(&notice_id)]
        ],
    );
    let windows = runtime.runtime().statement_host().read(Statement { sql: "SELECT (SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor=? AND window_id IN (SELECT window_id FROM mail_notification_window_items WHERE thread_id=?)), (SELECT COUNT(*) FROM mail_notification_window_items WHERE change_id=?)", args: vec![text(&recipient), text(&thread), text(&items[0].change_id)] }).await.unwrap();
    assert_eq!(
        windows.rows,
        vec![vec![
            SqlValue::Integer(0.try_into().unwrap()),
            SqlValue::Integer(0.try_into().unwrap())
        ]]
    );
    fired.release();
    let observer = f.fresh_caller(&observer).await;
    let left = call(
        &f.host,
        &observer,
        Some(f.workspace.clone()),
        7404,
        m::WorkspaceOperation::LeaveThread {
            thread_id: thread.clone(),
        },
    )
    .await;
    assert!(matches!(
        left.result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
    ));
    let after = runtime.runtime().statement_host().read(Statement { sql: "SELECT message_id,state FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice'", args: vec![text(&recipient), text(&thread)] }).await.unwrap();
    assert_eq!(after.rows, vec![vec![text(&notice_id), text("cancelled")]]);
    let direct = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT message_id,state,message_kind FROM mail_messages WHERE message_id=?",
            args: vec![text(&direct_id)],
        })
        .await
        .unwrap();
    assert_eq!(
        direct.rows,
        vec![vec![text(&direct_id), text("queued"), text("direct")]]
    );
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .read(projected_mail())
            .await
            .unwrap()
            .rows,
        [[text("direct_message"), text(&direct_id)]],
    );
    f.host.close().await;
}

#[tokio::test]
async fn indexed_cancellation_isolates_unrelated_corrupt_notice_and_cleans_side_table() {
    use fleet_contracts::mail_link::MailReceiptSettlement;
    use workspace_model::central_mail::ReceiptKind;
    let f = Fixture::new().await;
    let area = f.area(8520).await;
    let a = f.thread(8521, area.clone()).await;
    let b = f.thread(8522, area.clone()).await;
    let c = f.thread(8523, area).await;
    let (observer, recipient) = joined_observer(&f, &a).await;
    let mut address = session(&f.caller);
    address.session_id = "second-notice-observer".parse().unwrap();
    let (other, unrelated) = f.bind_fixture_session(address, &f.workspace).await;
    for (request, caller, thread) in [(8524, &observer, &b), (8525, &other, &c)] {
        let joined = call(
            &f.host,
            caller,
            Some(f.workspace.clone()),
            request,
            m::WorkspaceOperation::JoinThread {
                thread_id: thread.clone(),
                role: m::MemberRole::Observer,
            },
        )
        .await;
        assert!(matches!(
            joined.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
        ));
    }
    for (request, thread) in [(8526, &a), (8527, &b), (8528, &c)] {
        created(f.call(request, post(thread, vec![])).await);
    }
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let store = runtime.runtime().statement_host();
    f.advance(Duration::from_secs(900)).await;
    runtime.after_event().await.unwrap();
    let notices = store.read(Statement {
        sql: "SELECT recipient_actor,message_id,source_thread_id,delivery_window_ends_at FROM mail_messages WHERE message_kind='notice' AND state='queued'",
        args: vec![],
    }).await.unwrap();
    assert_eq!(notices.rows.len(), 3);
    let collated = notices
        .rows
        .iter()
        .find(|row| row[0] == text(&recipient))
        .unwrap();
    assert_eq!(collated[2], text(&a));
    let damaged = notices
        .rows
        .iter()
        .find(|row| row[0] == text(&unrelated))
        .unwrap();
    assert_eq!(damaged[2], text(&c));
    let author = notices
        .rows
        .iter()
        .find(|row| row[0] != text(&recipient) && row[0] != text(&unrelated))
        .unwrap();
    let indexed = async |message: &SqlValue| {
        store.read(Statement {
            sql: "SELECT thread_id FROM mail_notice_items WHERE message_id=? ORDER BY change_id",
            args: vec![message.clone()],
        }).await.unwrap().rows
    };
    let state = async |message: &SqlValue| {
        store
            .read(Statement {
                sql: "SELECT state FROM mail_messages WHERE message_id=?",
                args: vec![message.clone()],
            })
            .await
            .unwrap()
            .rows
    };
    let original = indexed(&collated[1]).await;
    assert_eq!(original.len(), 2);
    assert!(original.contains(&vec![text(&a)]) && original.contains(&vec![text(&b)]));
    assert_eq!(indexed(&damaged[1]).await, [[text(&c)]]);
    assert!(!indexed(&author[1]).await.is_empty());
    corruption::execute(
        &f,
        "UPDATE mail_messages SET body='not-json' WHERE message_id=?",
        vec![damaged[1].clone()],
    )
    .await;
    assert_eq!(
        store
            .read(Statement {
                sql: "SELECT body FROM mail_messages WHERE message_id=?",
                args: vec![damaged[1].clone()],
            })
            .await
            .unwrap()
            .rows,
        [[text("not-json")]]
    );
    let observer = f.fresh_caller(&observer).await;
    for (request, thread) in [(8529, &b), (8530, &a)] {
        let left = call(
            &f.host,
            &observer,
            Some(f.workspace.clone()),
            request,
            m::WorkspaceOperation::LeaveThread {
                thread_id: thread.clone(),
            },
        )
        .await;
        assert!(matches!(
            left.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
        ));
        if thread == &b {
            assert_eq!(state(&collated[1]).await, [[text("queued")]]);
            assert_eq!(indexed(&collated[1]).await, [[text(&a)]]);
            let body = store
                .read(Statement {
                    sql: "SELECT body FROM mail_messages WHERE message_id=?",
                    args: vec![collated[1].clone()],
                })
                .await
                .unwrap();
            let SqlValue::Text(json) = &body.rows[0][0] else {
                panic!("missing body")
            };
            let MessageBody::Notice { items } = serde_json::from_str(json).unwrap() else {
                panic!("notice")
            };
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].thread_id.as_ref(), Some(&a));
        } else {
            assert_eq!(state(&collated[1]).await, [[text("cancelled")]]);
            assert!(indexed(&collated[1]).await.is_empty());
        }
        assert_eq!(indexed(&damaged[1]).await, [[text(&c)]]);
    }

    let SqlValue::Text(delivered) = &author[1] else {
        panic!("notice id")
    };
    let delivered: workspace_ids::MessageId = delivered.parse().unwrap();
    let caller = f.fresh_caller(&f.caller).await;
    let settlement = runtime
        .apply_delivery_receipt(
            &caller.connection().attachment(),
            &delivered,
            ReceiptKind::Delivered {
                arrived_at: f.clock.utc_now(),
            },
        )
        .await
        .unwrap();
    assert_eq!(settlement, MailReceiptSettlement::Applied);
    assert_eq!(state(&author[1]).await, [[text("delivered")]]);
    assert!(indexed(&author[1]).await.is_empty());

    let SqlValue::Text(deadline) = &damaged[3] else {
        panic!("missing expiry")
    };
    let expiry: m::Timestamp = deadline.parse().unwrap();
    assert_eq!(state(&damaged[1]).await, [[text("queued")]]);
    assert_eq!(indexed(&damaged[1]).await, [[text(&c)]]);
    f.set_utc(expiry).await;
    runtime.after_event().await.unwrap();
    assert_eq!(state(&damaged[1]).await, [[text("cancelled")]]);
    assert!(indexed(&damaged[1]).await.is_empty());
    f.host.close().await;
}

#[tokio::test]
async fn leave_removes_only_the_cancelled_notice_projection_and_rehomes_the_partial_notice() {
    use central_storage::{
        AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, StatementBatch,
    };
    use workspace_model::central_mail::{NoticeItem, NoticeSource};

    let fixture = Fixture::new().await;
    let area = fixture.area(7450).await;
    let left_thread = fixture.thread(7451, area.clone()).await;
    let other_thread = fixture.thread(7452, area.clone()).await;
    let last_thread = fixture.thread(7457, area).await;
    let (observer, recipient) = joined_observer(&fixture, &left_thread).await;
    let runtime = fixture
        .host
        .central(fixture.caller.organization_id())
        .await
        .unwrap();
    let store = runtime.runtime().statement_host();
    let other_recipient: m::ActorIdentityId = id(7453);
    let cancelled: m::MessageId = id(7454);
    let partial: m::MessageId = id(7455);
    let unrelated: m::MessageId = id(7456);
    let item = |number, thread: &m::ThreadId| NoticeItem {
        workspace_id: fixture.workspace.clone(),
        thread_id: Some(thread.clone()),
        change_id: id(number),
        position: u64::from(number).try_into().unwrap(),
        item: m::ItemRef::Thread(thread.clone()),
        actor: recipient.clone(),
        event: m::ChangeEvent::Resolved,
    };
    let retained = item(7462, &other_thread);
    let last = item(7465, &last_thread);
    let mut statements = Vec::new();
    let now = fixture.clock.utc_now();
    let mut next_item = 7470;
    for (message, actor, items) in [
        (&cancelled, &recipient, vec![item(7460, &left_thread)]),
        (
            &partial,
            &recipient,
            vec![item(7461, &left_thread), retained.clone(), last.clone()],
        ),
        (&unrelated, &other_recipient, vec![item(7463, &left_thread)]),
    ] {
        let first = &items[0];
        let source = NoticeSource {
            change_id: first.change_id.clone(),
            recipient_actor: actor.clone(),
            workspace_id: first.workspace_id.clone(),
            thread_id: first.thread_id.clone(),
        };
        let mut message_id = Some(message.to_string());
        let (insert, _) =
            fleet_mail::plan_sourced_notice(session(&observer), items, source, now, || {
                Ok(message_id.take().unwrap_or_else(|| {
                    next_item += 1;
                    id::<m::MessageId>(next_item).to_string()
                }))
            })
            .unwrap();
        statements.extend(insert);
    }
    assert!(matches!(
        store
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

    let projected = |message: &m::MessageId| Statement {
        sql: "SELECT due_entry_id,occurrence_ms,base_due_ms,effective_due_ms,updated_at FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?",
        args: vec![text(message)],
    };
    let owner = |message: &m::MessageId| Statement {
        sql: "SELECT body,state,source_change_id,source_workspace_id,source_thread_id,updated_at FROM mail_messages WHERE message_id=?",
        args: vec![text(message)],
    };
    let partial_before = store.read(projected(&partial)).await.unwrap();
    let unrelated_before = store.read(owner(&unrelated)).await.unwrap();
    let unrelated_due = store.read(projected(&unrelated)).await.unwrap();
    assert_eq!(partial_before.rows.len(), 1);
    assert_eq!(unrelated_due.rows.len(), 1);
    assert_eq!(
        store.read(projected(&cancelled)).await.unwrap().rows.len(),
        1
    );

    let observer = fixture.fresh_caller(&observer).await;
    let left = call(
        &fixture.host,
        &observer,
        Some(fixture.workspace.clone()),
        7464,
        m::WorkspaceOperation::LeaveThread {
            thread_id: left_thread,
        },
    )
    .await;
    assert!(matches!(
        left.result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
    ));
    let after = store.read(owner(&partial)).await.unwrap();
    assert_eq!(row_text(&after.rows[0][1]), "queued");
    let partial_body = serde_json::from_str::<MessageBody>(row_text(&after.rows[0][0])).unwrap();
    assert_eq!(
        partial_body,
        MessageBody::Notice {
            items: vec![retained.clone(), last]
        }
    );
    assert_eq!(
        &after.rows[0][2..5],
        [
            text(retained.change_id),
            text(retained.workspace_id),
            text(&other_thread)
        ]
    );
    assert_eq!(
        store.read(projected(&partial)).await.unwrap(),
        partial_before
    );
    assert_eq!(
        store.read(owner(&unrelated)).await.unwrap(),
        unrelated_before
    );
    assert_eq!(
        store.read(projected(&unrelated)).await.unwrap(),
        unrelated_due
    );
    assert_eq!(
        row_text(&store.read(owner(&cancelled)).await.unwrap().rows[0][1]),
        "cancelled"
    );
    assert!(
        store
            .read(projected(&cancelled))
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    let plan = fleet_mail::plan_cancel_queued_notices_held(
        store,
        &fixture.workspace,
        [
            (&other_thread, Some(&recipient)),
            (&last_thread, Some(&recipient)),
        ],
        fixture.clock.utc_now(),
    )
    .await
    .unwrap();
    assert_eq!(
        plan.len(),
        5,
        "two edits, two item deletions and one expiry removal"
    );
    let mut rejected = plan.clone();
    rejected.push(GuardedStatement {
        statement: Statement {
            sql: "UPDATE mail_messages SET state='delivered' WHERE 0",
            args: vec![],
        },
        expect: RowExpectation::Exactly(1),
    });
    let rolled_back = store
        .run_batch(StatementBatch {
            statements: rejected,
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(rolled_back, BatchOutcome::GuardFailed { .. }));
    assert_eq!(store.read(owner(&partial)).await.unwrap(), after);
    assert_eq!(
        store.read(projected(&partial)).await.unwrap(),
        partial_before
    );
    let done = store
        .run_batch(StatementBatch {
            statements: plan,
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(done, BatchOutcome::Applied { .. }));
    let final_owner = store.read(owner(&partial)).await.unwrap();
    assert_eq!(row_text(&final_owner.rows[0][1]), "cancelled");
    let final_body =
        serde_json::from_str::<MessageBody>(row_text(&final_owner.rows[0][0])).unwrap();
    assert_eq!(final_body, MessageBody::Notice { items: vec![] });
    assert!(
        store
            .read(projected(&partial))
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    fixture.host.close().await;
}

fn row_text(value: &SqlValue) -> &str {
    let SqlValue::Text(text) = value else {
        panic!("expected stored text, got {value:?}");
    };
    text
}

fn drain_state(f: &Fixture) -> Statement {
    Statement {
        sql: "SELECT drained_through_position, drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
        args: vec![text(&f.workspace)],
    }
}

fn stored_position(value: &SqlValue) -> u64 {
    let SqlValue::Integer(position) = value else {
        panic!("expected position, got {value:?}")
    };
    position.get().try_into().unwrap()
}

#[tokio::test]
async fn post_drain_skips_queued_notice_scan_and_ignores_unrelated_corrupt_notice() {
    let f = Fixture::new().await;
    let area = f.area(8500).await;
    let thread = f.thread(8501, area).await;
    let (_, recipient) = joined_observer(&f, &thread).await;
    created(f.call(8502, post(&thread, vec![])).await);
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let store = runtime.runtime().statement_host();
    f.advance(Duration::from_secs(900)).await;
    runtime.after_event().await.unwrap();
    corruption::execute(&f, "UPDATE mail_messages SET body='not-json' WHERE recipient_actor=? AND state='queued' AND message_kind='notice'", vec![text(&recipient)]).await;
    let damaged = || Statement {
        sql: "SELECT body FROM mail_messages WHERE recipient_actor=? AND state='queued' AND message_kind='notice'",
        args: vec![text(&recipient)],
    };
    assert_eq!(
        store.read(damaged()).await.unwrap().rows,
        [[text("not-json")]]
    );
    let before = store.read(drain_state(&f)).await.unwrap();
    let reply = f.call(8503, post(&thread, vec![])).await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { position, .. }) = reply.result
    else {
        panic!("post refused")
    };
    assert!(position.get() > stored_position(&before.rows[0][0]));
    let after = store.read(drain_state(&f)).await.unwrap();
    assert_eq!(stored_position(&after.rows[0][0]), position.get());
    assert_eq!(after.rows[0][1], SqlValue::Null);
    assert_eq!(
        runtime.drain_workspace(&f.workspace).await.unwrap().through,
        position
    );
    assert_eq!(
        store.read(damaged()).await.unwrap().rows,
        [[text("not-json")]]
    );
    f.host.close().await;
}

#[tokio::test]
async fn large_workspace_backlog_drains_in_bounded_pages_without_skipping_changes() {
    let f = Fixture::new().await;
    f.area(8510).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let store = runtime.runtime().statement_host();
    let _alarm_driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let drains = runtime.runtime().legacy_unit_invocations().drains;
    let base_pos = seed_drain_backlog(&f).await;
    for (offset, pending) in [(250, true), (260, false)] {
        let page = runtime.drain_workspace(&f.workspace).await.unwrap();
        assert_eq!(page.through.get(), base_pos + offset);
        let cursor = store.read(drain_state(&f)).await.unwrap();
        assert_eq!(stored_position(&cursor.rows[0][0]), base_pos + offset);
        if pending {
            assert!(matches!(&cursor.rows[0][1], SqlValue::Text(_)));
        } else {
            assert_eq!(cursor.rows[0][1], SqlValue::Null);
        }
        assert_eq!(runtime.runtime().legacy_unit_invocations().drains, drains);
    }
    drop(_alarm_driver);
    f.host.close().await;
}

async fn seed_drain_backlog(f: &Fixture) -> u64 {
    let runtime = super::super::engine_v2_support::runtime(f).await;
    let store = runtime.runtime().statement_host();
    let base = runtime
        .runtime()
        .inspect_workspace(
            &f.workspace,
            Statement {
                sql: "SELECT COALESCE(MAX(position), 0) FROM workspace_changes",
                args: vec![],
            },
        )
        .await
        .unwrap();
    let base_pos = stored_position(&base.rows[0][0]);
    assert_eq!(
        store.read(drain_state(f)).await.unwrap().rows,
        [[base.rows[0][0].clone(), SqlValue::Null]]
    );
    f.workspace_execute(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 260)
         INSERT INTO workspace_changes(change_id,position,item_kind,item_id,change_kind,actor,created_at,updated_at)
         SELECT printf('019f0000-0000-7000-8000-%012x', n), ?1+n, 'area',
                printf('019f0000-0000-7000-8001-%012x', n), 'created', actor, created_at, updated_at
         FROM seq CROSS JOIN workspace_changes WHERE position=?1",
        vec![base.rows[0][0].clone()],
        central_storage::RowExpectation::Exactly(260),
    ).await;

    base_pos
}

#[tokio::test]
async fn another_write_preserves_the_page_continuation_until_its_drain() {
    use super::super::engine_v2_support::{assert_drain_parity, integer, rows, runtime, stamp};
    let f = Fixture::new().await;
    f.area(8520).await;
    let runtime = runtime(&f).await;
    let _park = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::BeforeDriveGuard, "driver");
    let base = seed_drain_backlog(&f).await;
    let now = f.clock.utc_now();
    let first = runtime.drain_workspace(&f.workspace).await.unwrap();
    assert_eq!(first.through.get(), base + 250);
    assert_drain_parity(&f).await;
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::AfterStoreApplied);
    let observed = async {
        held.until_held().await;
        let times = rows(&runtime,
            "SELECT drain_due_at,base_due_ms,effective_due_ms FROM mail_workspace_drains JOIN engine_due_entries ON subject_key=workspace_id WHERE work_kind='workspace_drain' AND entry_role='item' AND workspace_id=?",
            vec![text(&f.workspace)]).await;
        assert_eq!(
            times,
            [[
                stamp(now),
                integer(now.timestamp_millis()),
                integer(now.timestamp_millis())
            ]]
        );
        held.release();
    };
    tokio::join!(f.area(8521), observed);
    let cursor = runtime
        .runtime()
        .statement_host()
        .read(drain_state(&f))
        .await
        .unwrap();
    assert_eq!(stored_position(&cursor.rows[0][0]), base + 261);
    assert_eq!(cursor.rows[0][1], SqlValue::Null);
    assert_drain_parity(&f).await;
    f.host.close().await;
}
