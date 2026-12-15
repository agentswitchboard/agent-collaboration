use super::*;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult, MessageBody,
    MessageSender,
};

#[tokio::test]
async fn leave_cancels_the_fired_collated_message_but_not_direct_mail() {
    let f = Fixture::new().await;
    let area = f.area(7400).await;
    let thread = f.thread(7401, area).await;
    let (observer, recipient) = joined_observer(&f, &thread).await;
    created(f.call(7402, post(&thread, vec![])).await);
    // Put the direct cutoff after this notice's 15-minute mark.
    f.clock.0.fetch_add(1_000, Ordering::SeqCst);
    let direct = f
        .host
        .request_central(
            &f.caller,
            CentralMailRequest {
                request_id: id(7403),
                operation: CentralMailOperation::SendMessage {
                    to: session(&observer),
                    body: "direct remains queued".to_owned().try_into().unwrap(),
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
    }) = direct
    else {
        panic!("direct send refused: {direct:?}")
    };
    let runtime = f.host.central(&f.caller.organization_id).await;
    f.clock.0.fetch_add(899_000, Ordering::SeqCst);
    // The observer's join also opened a window for the thread creator.
    assert_eq!(runtime.after_event().await.unwrap().windows_fired, 2);
    let query = || Statement {
        sql: "SELECT message_id,sender,body,state FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice'",
        args: vec![text(&recipient), text(&thread)],
    };
    let before = runtime.read(query()).await.unwrap();
    assert_eq!(before.rows.len(), 1);
    let (SqlValue::Text(message_id), SqlValue::Text(sender), SqlValue::Text(body)) =
        (&before.rows[0][0], &before.rows[0][1], &before.rows[0][2])
    else {
        panic!("notice encoding")
    };
    let notice_id: workspace_ids::MessageId = message_id.parse().unwrap();
    assert_eq!(
        serde_json::from_str::<MessageSender>(sender).unwrap(),
        MessageSender::Central
    );
    assert!(
        matches!(serde_json::from_str::<MessageBody>(body).unwrap(), MessageBody::Notice { items } if items.len() == 1)
    );
    assert_eq!(before.rows[0][3], text("queued"));
    let projected_mail = || Statement {
        sql: "SELECT work_kind, subject_key FROM engine_due_entries WHERE subject_key IN (?, ?) ORDER BY work_kind",
        args: vec![text(&notice_id), text(&direct_id)],
    };
    assert_eq!(
        runtime.read(projected_mail()).await.unwrap().rows,
        [
            [text("direct_message"), text(&direct_id)],
            [text("system_message_expiry"), text(&notice_id)]
        ],
    );
    let observer = fresh_auth(&f.host, &observer);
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
    let after = runtime.read(query()).await.unwrap();
    assert_eq!(after.rows.len(), 1);
    assert_eq!(after.rows[0][0], text(&notice_id));
    assert_eq!(after.rows[0][1], before.rows[0][1]);
    let SqlValue::Text(body) = &after.rows[0][2] else {
        panic!("cancelled notice body")
    };
    assert!(
        matches!(serde_json::from_str::<MessageBody>(body).unwrap(), MessageBody::Notice { items } if items.is_empty())
    );
    assert_eq!(after.rows[0][3], text("cancelled"));
    let direct = runtime
        .read(Statement {
            sql: "SELECT state FROM mail_messages WHERE message_id=? AND message_kind='direct'",
            args: vec![text(&direct_id)],
        })
        .await
        .unwrap();
    assert_eq!(direct.rows, vec![vec![text("queued")]]);
    assert_eq!(
        runtime.read(projected_mail()).await.unwrap().rows,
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
    let runtime = f.host.central(&f.caller.organization_id).await;
    let store = runtime.statement_host();
    f.clock.0.fetch_add(900_000, Ordering::SeqCst);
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
    let observer = fresh_auth(&f.host, &observer);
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
    let now = f.clock.0.load(Ordering::SeqCst);
    let authority = fleet_contracts::MachineConnectionAttachment::from_token_claims(
        f.caller.organization_id.clone(),
        session(&f.caller).machine_id,
        f.caller.enrollment_id.clone().try_into().unwrap(),
        f.caller.enrollment_id.clone().try_into().unwrap(),
        fleet_identity_protocol::UnixSeconds(now / 1000 + 600),
    );
    let receipt = ReceiptKind::Delivered {
        arrived_at: m::Timestamp::from_timestamp_millis(now).unwrap(),
    };
    let settlement = runtime
        .control::<Result<MailReceiptSettlement, central_storage::StoreFailure>>(
            "direct-receipt-fixture",
            &(authority, delivered, receipt),
        )
        .await
        .unwrap()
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
    f.clock.0.store(expiry.timestamp_millis(), Ordering::SeqCst);
    runtime.after_event().await.unwrap();
    assert_eq!(state(&damaged[1]).await, [[text("cancelled")]]);
    assert!(indexed(&damaged[1]).await.is_empty());
    f.host.close().await;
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
    let runtime = f.host.central(&f.caller.organization_id).await;
    let store = runtime.statement_host();
    f.clock.0.fetch_add(900_000, Ordering::SeqCst);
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
    let runtime = f.host.central(&f.caller.organization_id).await;
    let store = runtime.statement_host();
    let drains = runtime.legacy_unit_invocations().await.drains;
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
        assert_eq!(runtime.legacy_unit_invocations().await.drains, drains);
    }
    f.host.close().await;
}

async fn seed_drain_backlog(f: &Fixture) -> u64 {
    let runtime = super::super::engine_v2_support::runtime(f).await;
    let store = runtime.statement_host();
    let base = runtime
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

    let base = seed_drain_backlog(&f).await;
    let now = super::super::engine_v2_support::now(&f);
    let first = runtime.drain_workspace(&f.workspace).await.unwrap();
    assert_eq!(first.through.get(), base + 250);
    assert_drain_parity(&f).await;
    let pause = serde_json::json!({"workspace":f.workspace,"point":"afterStoreApplied"});
    assert!(runtime.control::<bool>("hold", &pause).await.unwrap());
    let observed = async {
        assert!(runtime.control::<bool>("until-held", &pause).await.unwrap());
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
        assert!(runtime.control::<bool>("release", &pause).await.unwrap());
    };
    tokio::join!(f.area(8521), observed);
    let cursor = runtime
        .statement_host()
        .read(drain_state(&f))
        .await
        .unwrap();
    assert_eq!(stored_position(&cursor.rows[0][0]), base + 261);
    assert_eq!(cursor.rows[0][1], SqlValue::Null);
    assert_drain_parity(&f).await;
    f.host.close().await;
}
