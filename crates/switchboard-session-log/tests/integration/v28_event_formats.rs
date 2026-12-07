//! V28, saved-log half: every saved event names its format version and encoding, a kept
//! version 1 log reads back as written, and an unknown version or encoding is refused (R41, R50).

use serde::Deserialize;
use sqlx::{Connection, SqliteConnection};
use switchboard_session_log::{
    SessionLogCodec, SessionLogDecodeError, SessionLogEventPayload, SessionLogGroupMember,
    SessionLogHistoryId, SessionLogStore, SessionLogStoreError, TurnEndOutcome, WaitCloseState,
};
use switchboard_session_payloads::ToolState;

use crate::session_log_fixtures::{
    AT_MS, add_session, event_with_request, open_store, shell_call, user_message,
};

const KEPT_V1_LOG: &str = include_str!("../fixtures/v1-plain-json-session-log.json");
const SYNTHETIC_ENCODING: &str = "syntheticReversedJson";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptLog {
    events: Vec<KeptEvent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptEvent {
    event_number: i64,
    format_version: i64,
    encoding: String,
    event_kind: String,
    request_id: String,
    body: String,
}

/// What the kept log says, written out independently of its bytes.
fn kept_log_payloads() -> Vec<SessionLogEventPayload> {
    vec![
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn id"),
        },
        SessionLogEventPayload::ItemFinished {
            item: user_message("item-user-1", 1, "please list the files"),
        },
        SessionLogEventPayload::ItemFinished {
            item: shell_call(
                "item-tool-2",
                2,
                "ls -la",
                ToolState::Completed {
                    output: None,
                    exit_code: Some(0),
                },
            ),
        },
        SessionLogEventPayload::ApprovalWaitOpened {
            private_ref: "wait-ref-1".to_owned(),
            turn_id: Some("turn-1".parse().expect("turn id")),
            item_id: Some("item-tool-2".parse().expect("item id")),
        },
        SessionLogEventPayload::ApprovalWaitClosed {
            private_ref: "wait-ref-1".to_owned(),
            turn_id: None,
            item_id: None,
            local_state: WaitCloseState::Closed,
        },
        SessionLogEventPayload::TurnEnded {
            turn_id: "turn-1".parse().expect("turn id"),
            outcome: TurnEndOutcome::Ended,
        },
    ]
}

fn reversed(text: &str) -> String {
    text.chars().rev().collect()
}

fn read_synthetic(body: &str) -> Result<String, SessionLogDecodeError> {
    Ok(reversed(body))
}

/// Writes rows into the log file exactly as stored columns, beside the store's own writer.
async fn write_raw_rows(
    folder: &std::path::Path,
    history: &SessionLogHistoryId,
    rows: &[KeptEvent],
) {
    let path = folder.join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut raw = SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("raw connection");
    let mut newest = 0;
    for (index, row) in rows.iter().enumerate() {
        sqlx::query(
            "INSERT INTO session_events (event_id, history_id, event_number, format_version, encoding, \
             request_id, event_kind, item_id, turn_id, body, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, ?, ?)",
        )
        .bind(format!("01930000-0000-7000-8000-{index:012}"))
        .bind(history.as_str())
        .bind(row.event_number)
        .bind(row.format_version)
        .bind(&row.encoding)
        .bind(&row.request_id)
        .bind(&row.event_kind)
        .bind(&row.body)
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut raw)
        .await
        .expect("raw insert");
        newest = newest.max(row.event_number);
    }
    sqlx::query("UPDATE session_histories SET newest_event_number = ? WHERE history_id = ?")
        .bind(newest)
        .bind(history.as_str())
        .execute(&mut raw)
        .await
        .expect("raw head");
    raw.close().await.expect("close raw");
}

async fn kept_history(folder: &std::path::Path) -> SessionLogHistoryId {
    let mut store = open_store(folder).await;
    let key = add_session(&mut store, "kept-session").await;
    let head = store.head(&key).await.expect("head").expect("session");
    drop(store);
    head.history_id
}

#[tokio::test]
async fn a_kept_version_one_log_reads_back_as_it_was_written() {
    let folder = tempfile::tempdir().expect("temp folder");
    let history = kept_history(folder.path()).await;
    let kept: KeptLog = serde_json::from_str(KEPT_V1_LOG).expect("kept log");
    write_raw_rows(folder.path(), &history, &kept.events).await;

    let mut store = open_store(folder.path()).await;
    let events = store
        .events_after(&history, 0, 100)
        .await
        .expect("a later Router reads the kept log");

    assert_eq!(
        events
            .iter()
            .map(|event| event.record.payload.clone())
            .collect::<Vec<_>>(),
        kept_log_payloads()
    );
    assert!(events.iter().all(|event| event.record.format_version == 1
        && event.record.encoding == "plainJson"
        && event.record.request_id.is_empty()));
    assert_eq!(
        events
            .iter()
            .map(|event| event.event_number)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
}

#[tokio::test]
async fn a_newer_encoding_reads_beside_the_kept_plain_log_only_where_the_router_knows_it() {
    let folder = tempfile::tempdir().expect("temp folder");
    let history = kept_history(folder.path()).await;
    let mut kept: KeptLog = serde_json::from_str(KEPT_V1_LOG).expect("kept log");
    let later_body = r#"{"kind":"turnStarted","turnId":"turn-2"}"#;
    kept.events.push(KeptEvent {
        event_number: 7,
        format_version: 1,
        encoding: SYNTHETIC_ENCODING.to_owned(),
        event_kind: "turnStarted".to_owned(),
        request_id: String::new(),
        body: reversed(later_body),
    });
    write_raw_rows(folder.path(), &history, &kept.events).await;

    let refused = open_store(folder.path())
        .await
        .events_after(&history, 0, 100)
        .await;
    let mut knowing = open_store(folder.path()).await.with_codec(
        SessionLogCodec::production().with_encoding(SYNTHETIC_ENCODING, read_synthetic),
    );
    let read = knowing
        .events_after(&history, 0, 100)
        .await
        .expect("both encodings read");

    assert!(
        matches!(
            refused,
            Err(SessionLogStoreError::Decode(SessionLogDecodeError::UnknownEncoding(ref name))) if name == SYNTHETIC_ENCODING
        ),
        "{refused:?}"
    );
    let mut expected = kept_log_payloads();
    expected.push(SessionLogEventPayload::TurnStarted {
        turn_id: "turn-2".parse().expect("turn id"),
    });
    assert_eq!(
        read.iter()
            .map(|event| event.record.payload.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        read.last().map(|event| event.record.encoding.as_str()),
        Some(SYNTHETIC_ENCODING)
    );
}

#[tokio::test]
async fn an_unknown_format_version_refuses_the_read_plainly() {
    let folder = tempfile::tempdir().expect("temp folder");
    let history = kept_history(folder.path()).await;
    write_raw_rows(
        folder.path(),
        &history,
        &[KeptEvent {
            event_number: 1,
            format_version: 2,
            encoding: "plainJson".to_owned(),
            event_kind: "turnStarted".to_owned(),
            request_id: String::new(),
            body: r#"{"kind":"turnStarted","turnId":"turn-1"}"#.to_owned(),
        }],
    )
    .await;

    let read = open_store(folder.path())
        .await
        .events_after(&history, 0, 100)
        .await;

    assert!(
        matches!(
            read,
            Err(SessionLogStoreError::Decode(
                SessionLogDecodeError::UnknownFormatVersion(2)
            ))
        ),
        "{read:?}"
    );
}

#[tokio::test]
async fn an_empty_and_a_synthetic_nonempty_request_id_survive_save_and_reopen() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "requests").await;
    let m3_event = event_with_request(
        &store,
        "",
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn id"),
        },
    );
    // No M4 command exists; this nonempty id is synthetic, to prove the column keeps it.
    let synthetic = event_with_request(
        &store,
        "req-synthetic-0193",
        SessionLogEventPayload::TurnEnded {
            turn_id: "turn-1".parse().expect("turn id"),
            outcome: TurnEndOutcome::Ended,
        },
    );
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![m3_event, synthetic],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    drop(store);

    let mut reopened: SessionLogStore = open_store(folder.path()).await;
    let head = reopened.head(&key).await.expect("head").expect("session");
    let events = reopened
        .events_after(&head.history_id, 0, 10)
        .await
        .expect("events");

    assert_eq!(
        events
            .iter()
            .map(|event| event.record.request_id.as_str())
            .collect::<Vec<_>>(),
        ["", "req-synthetic-0193"]
    );
}
