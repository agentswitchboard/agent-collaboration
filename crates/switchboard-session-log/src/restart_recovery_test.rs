use switchboard_session_payloads::{AssistantBody, ItemBody};

use crate::{
    DraftLayout, DraftPart, DraftRowInput, ItemState, SessionLogEventContext, SessionLogEventId,
    SessionLogEventPayload, SessionLogGroupMember, SessionLogKey, SessionLogStore, WaitCloseState,
    WaitLocalState,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
};

async fn open_turn_item_and_wait(store: &mut SessionLogStore, key: &SessionLogKey) {
    let turn = event(
        store,
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn id"),
        },
    );
    let item = event(
        store,
        SessionLogEventPayload::ItemOpened {
            item: assistant_message("item-1", 1, ""),
        },
    );
    let wait = crate::NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), AT_MS),
        request_id: String::new(),
        payload: SessionLogEventPayload::ApprovalWaitOpened {
            private_ref: "wait-ref-1".to_owned(),
            turn_id: Some("turn-1".parse().expect("turn id")),
            item_id: Some("item-1".parse().expect("item id")),
        },
        context: SessionLogEventContext {
            router_run_id: Some("run-1".to_owned()),
            ..SessionLogEventContext::default()
        },
    };
    let history_id = store
        .head(key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    store
        .commit_group(
            &[
                SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: vec![turn, item, wait],
                },
                SessionLogGroupMember::Draft(DraftRowInput {
                    session_key: key.clone(),
                    history_id,
                    item_id: "item-1".parse().expect("item id"),
                    part: DraftPart::Text,
                    attempt: 1,
                    revision: 1,
                    extends_revision: 0,
                    layout: DraftLayout::Replace,
                    text: "saved so far".to_owned(),
                    captured_at_ms: AT_MS,
                }),
            ],
            AT_MS,
        )
        .await
        .expect("open work");
}

#[tokio::test]
async fn a_restart_closes_each_open_turn_item_and_wait_once_with_the_last_saved_text() {
    let (_folder, mut store, key) = store_with_session("repair").await;
    open_turn_item_and_wait(&mut store, &key).await;

    let first = store.repair_open_work(AT_MS).await.expect("repair");
    let second = store.repair_open_work(AT_MS).await.expect("second repair");
    let head = store.head(&key).await.expect("head").expect("session");
    let events = store
        .events_after(&head.history_id, 3, 10)
        .await
        .expect("events");
    let view = store.view(&head.history_id).await.expect("view");
    let waits = store.approval_waits().await.expect("waits");

    assert_eq!((first.items, first.turns, first.waits), (1, 1, 1));
    assert!(
        !second.closed_anything(),
        "a repair already saved is skipped"
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.record.payload.kind())
            .collect::<Vec<_>>(),
        ["approvalWaitClosed", "itemInterrupted", "turnInterrupted"]
    );
    assert_eq!(
        events.first().map(|event| &event.record.payload),
        Some(&SessionLogEventPayload::ApprovalWaitClosed {
            private_ref: "wait-ref-1".to_owned(),
            turn_id: Some("turn-1".parse().expect("turn id")),
            item_id: Some("item-1".parse().expect("item id")),
            local_state: WaitCloseState::Interrupted,
        }),
        "the repair's close names the same turn and item as the open"
    );
    assert!(view.iter().all(|row| row.state == ItemState::Interrupted));
    assert!(view.iter().any(|row| matches!(
        &row.item.body,
        ItemBody::Assistant { body: AssistantBody::Message { text }, .. } if text.text() == "saved so far"
    )));
    assert!(
        waits
            .iter()
            .all(|wait| wait.local_state == WaitLocalState::Interrupted)
    );
    assert_eq!(store.draft_row_count().await.expect("drafts"), 0);
}

#[tokio::test]
async fn an_idle_session_gets_no_new_event_on_restart() {
    let (_folder, mut store, key) = store_with_session("idle").await;
    let finished = event(
        &store,
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("item-1", 1, "done"),
        },
    );
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![finished],
            }],
            AT_MS,
        )
        .await
        .expect("finish");

    let report = store.repair_open_work(AT_MS).await.expect("repair");
    let head = store.head(&key).await.expect("head").expect("session");

    assert!(!report.closed_anything());
    assert_eq!(head.newest_event_number, 1);
}

/// Capture raw SQLite values, including a BLOB where text was expected. The
/// approval wait has its own repair and is intentionally outside this snapshot.
async fn damaged_item_rows(store: &mut SessionLogStore) -> (String, Option<String>, String) {
    sqlx::query_as(
        "SELECT json_array(i.item_row_id,i.history_id,i.item_id,i.turn_id,i.group_id,i.place,i.item_state,
                i.latest_event_id,i.agent_message_id,i.agent_tool_call_id,i.created_at,i.updated_at),
            CASE WHEN e.event_id IS NOT NULL THEN json_array(e.event_id,e.history_id,e.event_number,
                e.format_version,e.encoding,e.request_id,e.event_kind,e.item_id,e.turn_id,
                typeof(e.body),hex(e.body),e.created_at,e.updated_at) END,
            json_array(d.draft_row_id,d.history_id,d.item_id,d.part_key,d.attempt,d.ordinal,
                d.extends_revision,d.layout,d.encoding,d.byte_len,hex(d.text),d.captured_at,
                d.created_at,d.updated_at,d.cut,d.full_byte_len,d.cut_head_byte_len)
         FROM session_items AS i LEFT JOIN session_events AS e ON e.event_id=i.latest_event_id
         JOIN session_drafts AS d ON d.history_id=i.history_id AND d.item_id=i.item_id
         WHERE i.item_id='item-1'"
    ).fetch_one(&mut store.connection).await.expect("raw item, event and draft")
}

async fn check_unreadable_item(damage: &'static str) {
    use switchboard_session_payloads::{FirstSeenAtMs, SessionBody};
    let (folder, mut store, key) = store_with_session("bad").await;
    open_turn_item_and_wait(&mut store, &key).await;
    let history = store
        .head(&key)
        .await
        .expect("read")
        .expect("head")
        .history_id;
    let neighbour = assistant_message("item-2", 2, "good");
    let save = event(
        &store,
        SessionLogEventPayload::ItemOpened {
            item: neighbour.clone(),
        },
    );
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![save],
            }],
            AT_MS,
        )
        .await
        .expect("second item");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut store.connection)
        .await
        .expect("simulate broken link");
    sqlx::query(damage)
        .execute(&mut store.connection)
        .await
        .expect("damage one event");
    let before = damaged_item_rows(&mut store).await;
    let path = folder.path().join(crate::SESSION_LOG_FILE_NAME);
    store.close().await.expect("close");
    let mut store = SessionLogStore::open(&path).await.expect("reopen");
    let first = store
        .repair_open_work(AT_MS + 1)
        .await
        .expect("partial repair");
    assert_eq!((first.waits, first.items, first.turns), (1, 1, 1));
    let second = store.repair_open_work(AT_MS + 2).await.expect("repeat");
    assert!(!second.closed_anything());
    assert_eq!(first.unreadable.len(), 1);
    assert_eq!(second.unreadable, first.unreadable);
    assert_eq!(damaged_item_rows(&mut store).await, before);
    assert!(first.damaged_sessions.is_empty());
    assert_eq!(store.draft_row_count().await.expect("kept draft"), 1);
    let view = store.view(&history).await.expect("readable view");
    let [bad, good] = view.as_slice() else {
        panic!("item hidden")
    };
    assert_eq!(good.item, neighbour);
    assert_eq!(bad.state, ItemState::Interrupted);
    let mut notice = assistant_message("item-1", 1, "");
    notice.first_seen_at_ms =
        FirstSeenAtMs::try_from(u64::try_from(AT_MS).expect("time")).expect("time");
    notice.body = ItemBody::Session {
        body: SessionBody::Notice {
            text: "This part could not be read.".into(),
        },
    };
    assert_eq!(bad.item, notice);
    let page = store
        .items_as_of(
            &history,
            7,
            crate::PlaceWindow::Newer { after: 0, limit: 5 },
        )
        .await
        .expect("page");
    assert_eq!(
        page.iter().map(|row| &row.item).collect::<Vec<_>>(),
        [&notice, &neighbour]
    );
    assert_eq!(
        store
            .item_as_of(&history, "item-1", 7)
            .await
            .expect("single")
            .expect("notice")
            .item,
        notice
    );
    assert!(
        store
            .item_as_of(&history, "item-2", 3)
            .await
            .expect("early")
            .is_none()
    );
    let persisted: (String, i64) =
        sqlx::query_as("SELECT item_state,updated_at FROM session_items WHERE item_id='item-1'")
            .fetch_one(&mut store.connection)
            .await
            .expect("original");
    assert_eq!(persisted, ("open".to_owned(), AT_MS));
    let next = event(
        &store,
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-2".parse().expect("id"),
        },
    );
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key,
                events: vec![next],
            }],
            AT_MS + 3,
        )
        .await
        .expect("next turn");
    assert!(matches!(
        outcomes.as_slice(),
        [crate::SessionLogMemberOutcome::EventsSaved { .. }]
    ));
    if damage.contains("future") {
        assert!(store.events_after(&history, 0, 10).await.is_err());
        store.close().await.expect("close");
        let mut newer = SessionLogStore::open(&path)
            .await
            .expect("newer")
            .with_codec(
                crate::SessionLogCodec::production()
                    .with_encoding("future", |body| Ok(body.to_owned())),
            );
        let repaired = newer
            .repair_open_work(AT_MS + 4)
            .await
            .expect("repair again");
        assert_eq!(repaired.items, 1);
        let restored = newer.view(&history).await.expect("restored");
        assert_eq!(
            restored.first().map(|row| &row.item),
            Some(&assistant_message("item-1", 1, "saved so far"))
        );
    }
}

#[tokio::test]
async fn row_fault_missing_event_shows_a_notice() {
    check_unreadable_item("DELETE FROM session_events WHERE event_number=2").await;
}

#[tokio::test]
async fn row_fault_future_encoding_recovers_when_a_decoder_returns() {
    check_unreadable_item("UPDATE session_events SET encoding='future' WHERE event_number=2").await;
}

#[tokio::test]
async fn row_fault_wrong_body_type_never_panics() {
    check_unreadable_item("UPDATE session_events SET body=X'ff' WHERE event_number=2").await;
}

#[tokio::test]
async fn row_fault_each_broken_link_leaves_only_its_own_piece_open() {
    for (damage, expected) in [
        ("UPDATE session_drafts SET layout='unknown'", (0, 1, 1)),
        ("UPDATE session_turns SET turn_id=''", (1, 0, 1)),
        ("UPDATE approval_waits SET item_id=''", (1, 1, 0)),
        (
            "UPDATE session_histories SET newest_event_number=2",
            (0, 0, 0),
        ),
        (
            "UPDATE session_histories SET newest_event_number=-1",
            (0, 0, 0),
        ),
    ] {
        let (_folder, mut store, key) = store_with_session("broken").await;
        open_turn_item_and_wait(&mut store, &key).await;
        sqlx::query(damage)
            .execute(&mut store.connection)
            .await
            .expect("one fault");
        let report = store.repair_open_work(AT_MS + 1).await.expect("start");
        assert_eq!(report.unreadable.len(), 1);
        assert_eq!(
            report.damaged_sessions.contains(&key),
            expected == (0, 0, 0)
        );
        assert_eq!(
            (report.items, report.turns, report.waits),
            expected,
            "{damage}"
        );
        assert_eq!(
            store.draft_row_count().await.expect("draft"),
            1 - expected.0
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_events")
            .fetch_one(&mut store.connection)
            .await
            .expect("count");
        assert_eq!(
            u64::try_from(count).expect("count"),
            3 + expected.0 + expected.1 + expected.2
        );
    }
}

// Frozen format-one columns shared by the three releases. No current writer or
// encoder participates in the seed, including the open item and its saved draft.
const RELEASE_OPEN_WORK: &str = r#"
INSERT INTO session_headers VALUES
 ('01900000-0000-7000-8000-000000000001','release',NULL,NULL,NULL,NULL,
  '01900000-0000-7000-8000-000000000002',1000,1000);
INSERT INTO session_histories VALUES
 ('01900000-0000-7000-8000-000000000002','01900000-0000-7000-8000-000000000001',3,2,0,0,1000,1000);
INSERT INTO session_events VALUES
 ('01900000-0000-7000-8000-000000000003','01900000-0000-7000-8000-000000000002',
  1,1,'plainJson','','turnStarted',NULL,'turn-1',
  '{"kind":"turnStarted","turnId":"turn-1"}',1000,1000),
 ('01900000-0000-7000-8000-000000000004','01900000-0000-7000-8000-000000000002',
  2,1,'plainJson','','itemOpened','item-1','turn-1',
  '{"kind":"itemOpened","item":{"id":"item-1","turn":"turn-1","order":"1","firstSeenAtMs":1000,"body":{"kind":"assistant","group":{"id":"group-1","order":"1"},"body":{"kind":"message","text":{"text":"","cut":false}}}}}',1000,1000),
 ('01900000-0000-7000-8000-000000000005','01900000-0000-7000-8000-000000000002',
  3,1,'plainJson','','approvalWaitOpened','item-1','turn-1',
  '{"kind":"approvalWaitOpened","privateRef":"wait-ref-1","turnId":"turn-1","itemId":"item-1"}',1000,1000);
INSERT INTO session_turns VALUES
 ('01900000-0000-7000-8000-000000000006','01900000-0000-7000-8000-000000000002',
  'turn-1','open','01900000-0000-7000-8000-000000000003',NULL,NULL,1000,1000);
INSERT INTO session_items VALUES
 ('01900000-0000-7000-8000-000000000007','01900000-0000-7000-8000-000000000002',
  'item-1','turn-1','group-1',1,'open','01900000-0000-7000-8000-000000000004',NULL,NULL,1000,1000);
INSERT INTO approval_waits VALUES
 ('01900000-0000-7000-8000-000000000008','wait-ref-1','01900000-0000-7000-8000-000000000002',
  'turn-1','item-1','run-1','open','01900000-0000-7000-8000-000000000005',NULL,1000,1000);
INSERT INTO session_drafts VALUES
 ('01900000-0000-7000-8000-000000000009','01900000-0000-7000-8000-000000000002',
  'item-1','text',1,1,0,'replace','utf8',12,'saved so far',1000,1000,1000,0,NULL,NULL);
"#;

#[tokio::test]
async fn released_format_one_histories_close_without_substituting_items() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
    for (release, ceiling) in [
        ("0.1.198", 20_261_208_000_000_i64),
        ("0.1.210", 20_261_210_000_000),
        ("0.1.254", 20_261_210_000_000),
    ] {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join(crate::SESSION_LOG_FILE_NAME);
        let mut connection = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .expect("create");
        MIGRATIONS
            .run_direct(Some(ceiling), &mut connection, false)
            .await
            .expect("shipped migrations");
        sqlx::raw_sql(RELEASE_OPEN_WORK)
            .execute(&mut connection)
            .await
            .expect("released rows");
        connection.close().await.expect("stop");
        let mut upgraded = SessionLogStore::open(&path).await.expect("upgrade");
        let head = upgraded
            .head(&SessionLogKey::new("release"))
            .await
            .expect("head")
            .expect("session");
        let before = upgraded
            .events_after(&head.history_id, 0, 10)
            .await
            .expect("release events");
        assert_eq!(before.len(), 3);
        let report = upgraded.repair_open_work(AT_MS + 1).await.expect("repair");
        assert!(
            report.unreadable.is_empty() && report.damaged_sessions.is_empty(),
            "{release}"
        );
        assert_eq!((report.items, report.waits, report.turns), (1, 1, 1));
        let events = upgraded
            .events_after(&head.history_id, 0, 10)
            .await
            .expect("format one reader");
        assert!(events.starts_with(&before));
        assert_eq!(
            events
                .iter()
                .skip(3)
                .map(|e| e.record.payload.kind())
                .collect::<Vec<_>>(),
            ["approvalWaitClosed", "itemInterrupted", "turnInterrupted"]
        );
        let view = upgraded.view(&head.history_id).await.expect("view");
        assert_eq!(
            view.first().map(|entry| &entry.item),
            Some(&assistant_message("item-1", 1, "saved so far"))
        );
    }
}
