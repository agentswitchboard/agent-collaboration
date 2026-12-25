//! Messages the last release hid are read again after the upgrade, on the store it left behind.
#![expect(
    clippy::expect_used,
    reason = "A released store that cannot be filled must fail its test."
)]

use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use std::path::Path;
use switchboard_machine_core_store::{InboxStore, MachineLocalStore};
use workspace_ids::{MessageId, SessionRef};

/// The newest migration 0.1.255 shipped.
const LAST_RELEASED_MIGRATION: i64 = 20_261_222_000_000;
const SESSION: &str = "receiver";
const DAMAGED: u32 = 900;

fn id(number: u32) -> String {
    format!("019f0000-0000-7000-8000-{number:012}")
}

fn target(session: &str) -> Value {
    json!({ "machineId": id(1), "sessionId": session })
}

fn direct_handoff(state: Value) -> Value {
    json!({ "kind": "direct", "state": state })
}

fn seen_receipt() -> Value {
    json!({ "kind": "recorded" })
}

async fn insert(
    released: &mut SqliteConnection,
    number: u32,
    session: &str,
    body: Value,
    family: &str,
    handoff: Value,
) {
    let message = json!({
        "messageId": id(number),
        "sender": { "kind": "central" },
        "target": target(session),
        "body": body,
        "state": { "kind": "queued" },
        "source": null,
        "createdAt": "2026-12-20T00:00:00Z",
        "updatedAt": "2026-12-20T00:00:00Z",
    });
    let state = json!({
        "decision": { "kind": "accepted" },
        "receipt": { "kind": "confirmed" },
        "handoff": handoff,
        "family": family,
    });
    let arrived = i64::from(number);
    sqlx::query(
        "INSERT INTO inbox_messages
         (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(id(number))
    .bind(message.to_string())
    .bind(state.to_string())
    .bind(arrived)
    .bind(arrived)
    .bind((family == "direct").then_some(arrived + 900_000))
    .execute(released)
    .await
    .expect("the released store keeps the row");
}

type RawRow = (String, Option<String>, String, i64, i64, Option<i64>);

async fn raw_rows(path: &Path) -> Vec<RawRow> {
    let mut connection =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path))
            .await
            .expect("open the raw store");
    let rows = sqlx::query_as(
        "SELECT message_id, message_json, delivery_state_json, created_at, updated_at, expires_at
         FROM inbox_messages ORDER BY message_id",
    )
    .fetch_all(&mut connection)
    .await
    .expect("read every raw row");
    connection.close().await.expect("close the raw store");
    rows
}

/// A store as 0.1.255 leaves it, with a message in every handover state.
async fn fill_released_store(path: &Path) {
    let mut released = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await
    .expect("create the released store");
    let migrations = tempfile::tempdir().expect("released migrations");
    for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations"))
        .expect("read migrations")
    {
        let entry = entry.expect("migration entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        let version: i64 = name
            .split('_')
            .next()
            .and_then(|version| version.parse().ok())
            .expect("migration version");
        if version <= LAST_RELEASED_MIGRATION {
            std::fs::copy(entry.path(), migrations.path().join(name)).expect("copy migration");
        }
    }
    Migrator::new(migrations.path())
        .await
        .expect("load the released migrations")
        .run_direct(None, &mut released, false)
        .await
        .expect("apply the released migrations");

    let direct =
        || json!({ "kind": "direct", "body": "hello", "delivery": "auto", "replyTo": null });
    let attempt = id(500);
    for (number, handoff) in [
        (10, json!({ "kind": "pending" })),
        (11, direct_handoff(json!({ "kind": "waiting" }))),
        (
            12,
            direct_handoff(json!({ "kind": "writing", "attempt": attempt })),
        ),
        (13, direct_handoff(json!({ "kind": "notKnown" }))),
        (14, direct_handoff(json!({ "kind": "notSeen" }))),
        (
            15,
            direct_handoff(json!({
                "kind": "noticeRefused", "reason": "cannotSteer", "receipt": seen_receipt()
            })),
        ),
        (
            16,
            direct_handoff(json!({
                "kind": "seen", "completedAt": "2026-12-20T00:01:00Z", "receipt": seen_receipt()
            })),
        ),
        (17, json!({ "kind": "completed" })),
    ] {
        insert(&mut released, number, SESSION, direct(), "direct", handoff).await;
    }
    let wake = json!({
        "kind": "wake", "wakeId": id(600), "text": "check the build",
        "delivery": null, "generationGuard": null
    });
    insert(
        &mut released,
        18,
        SESSION,
        wake,
        "system",
        json!({ "kind": "pending" }),
    )
    .await;
    // More than one read chunk of messages the last release hid.
    for number in 100..180 {
        let not_seen = direct_handoff(json!({ "kind": "notSeen" }));
        insert(&mut released, number, SESSION, direct(), "direct", not_seen).await;
    }
    let not_seen = direct_handoff(json!({ "kind": "notSeen" }));
    insert(&mut released, 200, "another", direct(), "direct", not_seen).await;
    sqlx::query(
        "INSERT INTO inbox_messages
         (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at)
         VALUES (?, NULL, 'not json', ?, ?, NULL)",
    )
    .bind(id(DAMAGED))
    .bind(i64::from(DAMAGED))
    .bind(i64::from(DAMAGED))
    .execute(&mut released)
    .await
    .expect("the released store holds a damaged row");
    released.close().await.expect("close the released store");
}

#[tokio::test]
async fn messages_the_last_release_hid_are_readable_after_the_upgrade() {
    let root = tempfile::tempdir().expect("store root");
    let path = root.path().join("machine_local.sqlite");
    fill_released_store(&path).await;
    let released_rows = raw_rows(&path).await;

    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.expect("upgrade"));
    let receiver: SessionRef = serde_json::from_value(target(SESSION)).expect("receiver");
    // Every message of this session but the refused one, newest first.
    let readable: Vec<MessageId> = (100..180)
        .rev()
        .chain([18, 17, 16, 14, 13, 12, 11, 10])
        .map(|number| id(number).parse().expect("message id"))
        .collect();
    for limit in [1, 3, 32, 64, 65, 87, 200] {
        let page = store
            .direct_inbox_messages(&receiver, limit)
            .await
            .expect("read one page");
        let shown: Vec<_> = page.healthy.into_iter().map(|row| row.message_id).collect();
        let expected: Vec<_> = readable.iter().take(limit).cloned().collect();
        assert_eq!(shown, expected, "limit {limit}");
        let damaged: Vec<_> = page
            .corrupt_rows
            .iter()
            .map(|row| row.key.clone())
            .collect();
        assert_eq!(damaged, [id(DAMAGED)], "limit {limit}");
    }
    for (number, shown) in [(14, true), (15, false), (120, true), (200, false)] {
        let message: MessageId = id(number).parse().expect("message id");
        let found = store
            .direct_inbox_message(&receiver, &message)
            .await
            .expect("read one message");
        assert!(found.corrupt_rows.is_empty(), "message {number}");
        assert_eq!(found.healthy.is_some(), shown, "message {number}");
    }
    drop(store);
    assert_eq!(
        raw_rows(&path).await,
        released_rows,
        "the upgrade changes no row"
    );
}
