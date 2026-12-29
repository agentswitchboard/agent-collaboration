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
            private_ref: format!("wait-{}", key.as_str()),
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

async fn add_session(store: &mut SessionLogStore, name: &str) -> SessionLogKey {
    let key = SessionLogKey::new(name);
    store
        .ensure_session(
            &crate::SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .expect("session");
    key
}

/// A session an earlier run left with an open turn, item, draft and approval wait.
async fn with_open_work(store: &mut SessionLogStore, name: &str) -> SessionLogKey {
    let key = add_session(store, name).await;
    open_turn_item_and_wait(store, &key).await;
    key
}

#[tokio::test]
async fn a_restart_closes_each_open_turn_item_and_wait_once_with_the_last_saved_text() {
    let (_folder, mut store, key) = store_with_session("repair").await;
    open_turn_item_and_wait(&mut store, &key).await;

    let first = store.repair_open_work(AT_MS + 9_999).await.expect("repair");
    let second = store
        .repair_open_work(AT_MS + 10_000)
        .await
        .expect("second repair");
    let head = store.head(&key).await.expect("head").expect("session");
    let events = store
        .events_after(&head.history_id, 3, 10)
        .await
        .expect("events");
    let view = store.view(&head.history_id).await.expect("view");
    let waits = store.approval_waits().await.expect("waits");

    assert_eq!((first.items, first.turns, first.waits), (1, 1, 1));
    assert_eq!(
        first.closed_turns,
        vec![crate::RepairedTurn {
            session: key.clone(),
            turn_id: "turn-1".parse().expect("turn id"),
            agent_turn_id: None,
            started_at_ms: AT_MS,
        }]
    );
    assert!(
        !second.closed_anything(),
        "a repair already saved is skipped"
    );
    assert!(second.closed_turns.is_empty());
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
            private_ref: "wait-repair".to_owned(),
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

#[derive(Clone, Default)]
struct CapturedWarnings(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CapturedWarnings {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write(line)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A damaged `started_event_id` or `created_at` column on an open turn must never block or panic
/// restart repair: every open turn is closed, good turns still enter `closed_turns`, and each
/// damaged turn logs one warning line naming its history and turn.
#[tokio::test]
async fn damaged_notice_columns_never_block_or_panic_repair_and_good_turns_are_still_reported() {
    use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};

    let (folder, mut store, key) = store_with_session("damaged-notice-columns").await;
    let turn_ids = [
        "turn-good-1",
        "turn-bad-event",
        "turn-bad-created",
        "turn-good-2",
    ];
    let turn_events: Vec<_> = turn_ids
        .iter()
        .map(|turn_id| {
            event(
                &store,
                SessionLogEventPayload::TurnStarted {
                    turn_id: (*turn_id).parse().expect("turn id"),
                },
            )
        })
        .collect();
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: turn_events,
            }],
            AT_MS,
        )
        .await
        .expect("commit four open turns");
    let history_id = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;

    // Damage `started_event_id` (BLOB in TEXT column) on one turn and `created_at` (TEXT in
    // INTEGER column) on another, leaving two healthy open turns alongside them.
    {
        let db_path = folder.path().join(crate::SESSION_LOG_FILE_NAME);
        let mut conn =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&db_path))
                .await
                .expect("open session log to damage columns");
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut conn)
            .await
            .expect("disable foreign keys for fixture corruption");
        let damaged_event = sqlx::query(
            "UPDATE session_turns SET started_event_id = X'deadbeef' WHERE turn_id = 'turn-bad-event'",
        )
        .execute(&mut conn)
        .await
        .expect("damage started_event_id")
        .rows_affected();
        assert_eq!(damaged_event, 1);
        let damaged_created = sqlx::query(
            "UPDATE session_turns SET created_at = 'not-an-integer' WHERE turn_id = 'turn-bad-created'",
        )
        .execute(&mut conn)
        .await
        .expect("damage created_at")
        .rows_affected();
        assert_eq!(damaged_created, 1);
        conn.close().await.expect("close raw sqlite connection");
    }

    let log = CapturedWarnings::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let report = {
        let _guard = tracing::subscriber::set_default(subscriber);
        store.repair_open_work(AT_MS + 9_999).await.expect("repair")
    };

    // All four open turns are closed without panicking; only the two good turns are told.
    assert_eq!(report.turns, 4);
    assert_eq!(
        report.closed_turns,
        vec![
            crate::RepairedTurn {
                session: key.clone(),
                turn_id: "turn-good-1".parse().expect("turn id"),
                agent_turn_id: None,
                started_at_ms: AT_MS,
            },
            crate::RepairedTurn {
                session: key.clone(),
                turn_id: "turn-good-2".parse().expect("turn id"),
                agent_turn_id: None,
                started_at_ms: AT_MS,
            },
        ]
    );

    // Verify all four rows are now closed in SQLite.
    {
        let db_path = folder.path().join(crate::SESSION_LOG_FILE_NAME);
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&db_path)
                .read_only(true),
        )
        .await
        .expect("reopen session log read-only");
        let open_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_turns WHERE history_id = ? AND turn_state = 'open'",
        )
        .bind(history_id.as_str())
        .fetch_one(&mut conn)
        .await
        .expect("count open turns");
        assert_eq!(open_count, 0, "all four turns must be closed");
        let interrupted_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_turns WHERE history_id = ? AND turn_state = 'interrupted'",
        )
        .bind(history_id.as_str())
        .fetch_one(&mut conn)
        .await
        .expect("count interrupted turns");
        assert_eq!(interrupted_count, 4);
        conn.close().await.expect("close read-only connection");
    }

    // Each damaged turn emitted one warning line naming both history and turn.
    let captured = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let warn_lines: Vec<_> = captured
        .lines()
        .filter(|line| line.contains("WARN"))
        .collect();
    assert_eq!(
        warn_lines.len(),
        2,
        "expected exactly one warning per damaged turn: {captured}"
    );
    assert!(
        warn_lines
            .iter()
            .any(|line| line.contains(history_id.as_str()) && line.contains("turn-bad-event")),
        "missing warning for damaged started_event_id: {captured}"
    );
    assert!(
        warn_lines
            .iter()
            .any(|line| line.contains(history_id.as_str()) && line.contains("turn-bad-created")),
        "missing warning for damaged created_at: {captured}"
    );

    let second = store
        .repair_open_work(AT_MS + 10_000)
        .await
        .expect("second repair");
    assert!(!second.closed_anything());
    assert!(second.closed_turns.is_empty());

    // A turn whose own ID cannot be read stays open and is named. Nobody is told that it ended,
    // and the healthy turn after it is closed and reported all the same.
    let (bad_id_folder, mut bad_id_store, bad_id_key) = store_with_session("damaged-turn-id").await;
    let turns = ["turn-corrupt-id", "turn-healthy"].map(|turn_id| {
        event(
            &bad_id_store,
            SessionLogEventPayload::TurnStarted {
                turn_id: turn_id.parse().expect("turn id"),
            },
        )
    });
    bad_id_store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: bad_id_key.clone(),
                events: turns.to_vec(),
            }],
            AT_MS,
        )
        .await
        .expect("commit turn for damaged turn_id test");
    {
        let db_path = bad_id_folder.path().join(crate::SESSION_LOG_FILE_NAME);
        let mut conn =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&db_path))
                .await
                .expect("open session log to damage turn_id");
        let updated = sqlx::query(
            "UPDATE session_turns SET turn_id = X'deadbeef' WHERE turn_id = 'turn-corrupt-id'",
        )
        .execute(&mut conn)
        .await
        .expect("damage turn_id")
        .rows_affected();
        assert_eq!(updated, 1);
        conn.close().await.expect("close raw sqlite connection");
    }
    let report = bad_id_store
        .repair_open_work(AT_MS + 11_000)
        .await
        .expect("a damaged row does not end the start");
    assert_eq!(
        report.closed_turns,
        [crate::RepairedTurn {
            session: bad_id_key.clone(),
            turn_id: "turn-healthy".parse().expect("turn id"),
            agent_turn_id: None,
            started_at_ms: AT_MS,
        }]
    );
    assert_eq!(report.turns, 1);
    let left: Vec<_> = report
        .unreadable
        .iter()
        .map(|row| (row.session.clone(), row.table))
        .collect();
    assert_eq!(left, [(Some(bad_id_key), "session_turns")]);
}

#[path = "restart_row_faults_test.rs"]
mod row_faults;
