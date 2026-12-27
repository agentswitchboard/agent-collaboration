//! Outbox rows written before `20261227000000_outbox_notify_sender.sql` upgrade cleanly
//! with `notify_sender = 1` when read back through the real reader, and new `notify_sender = 0`
//! rows survive reopen across claiming and expiry.
#![expect(
    clippy::expect_used,
    reason = "A released store that cannot be filled or upgraded must fail its test."
)]

use serde_json::json;
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use std::{collections::BTreeSet, path::Path};
use switchboard_machine_core_store::{
    MacOutbox, MachineLocalStore, NewOutboxItem, OutboxInsert, OutboxQueuedWrite,
};
use workspace_ids::{RequestId, SessionRef};
use workspace_model::{
    Caller,
    central_mail::{MessageDelivery, SendMessageRequest},
};

/// The newest migration shipped before `20261227000000_outbox_notify_sender.sql`.
const LAST_RELEASED_MIGRATION: i64 = 20_261_226_000_000;
const CREATED_AT: i64 = 1_763_380_740_000;
const FLUSH_AT: i64 = 1_763_380_800_000;
const EXPIRES_AT: i64 = CREATED_AT + 15 * 60 * 1_000;

fn id(number: u32) -> String {
    format!("019f0000-0000-7000-8000-{number:012}")
}

fn caller(session: &str) -> Caller {
    serde_json::from_value(json!({
        "kind": "session",
        "value": { "machineId": id(1), "sessionId": session },
    }))
    .expect("caller")
}

fn direct_payload(request_id: &str, to_session: &str, body: &str) -> OutboxQueuedWrite {
    OutboxQueuedWrite::SendMessage {
        request_id: request_id.parse().expect("request id"),
        message: SendMessageRequest {
            to: SessionRef {
                machine_id: id(2).parse().expect("machine id"),
                session_id: to_session.parse().expect("session id"),
            },
            body: body.to_owned().try_into().expect("body"),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        },
    }
}

async fn fill_pre_upgrade_store(path: &Path) -> (RequestId, RequestId, Caller) {
    let mut released = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await
    .expect("create released store");
    let migrations = tempfile::tempdir().expect("released migrations");
    for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations"))
        .expect("read migrations")
    {
        let entry = entry.expect("migration entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        let version: i64 = name
            .split('_')
            .next()
            .and_then(|part| part.parse().ok())
            .expect("migration version");
        if version <= LAST_RELEASED_MIGRATION {
            std::fs::copy(entry.path(), migrations.path().join(name)).expect("copy migration");
        }
    }
    Migrator::new(migrations.path())
        .await
        .expect("load released migrations")
        .run_direct(None, &mut released, false)
        .await
        .expect("apply released migrations");

    let sender = caller("pre-upgrade-sender");
    let sender_json = serde_json::to_string(&sender).expect("caller json");
    let waiting_id: RequestId = id(10).parse().expect("waiting id");
    let sent_id: RequestId = id(11).parse().expect("sent id");

    for (request_id, state, body) in [
        (&waiting_id, "inOutbox", "waiting before upgrade"),
        (&sent_id, "sent", "in flight before upgrade"),
    ] {
        let payload = direct_payload(request_id.as_str(), "parent", body);
        let payload_json = serde_json::to_string(&payload).expect("payload json");
        sqlx::query(
            "INSERT INTO outbox_items
             (request_id, caller_json, payload_json, item_state, flush_at_ms, expires_at_ms,
              outcome_json, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, NULL, ?, ?)",
        )
        .bind(request_id.as_str())
        .bind(&sender_json)
        .bind(&payload_json)
        .bind(state)
        .bind(FLUSH_AT)
        .bind(EXPIRES_AT)
        .bind(CREATED_AT)
        .bind(CREATED_AT)
        .execute(&mut released)
        .await
        .expect("insert pre-upgrade row");
    }
    released.close().await.expect("close released store");
    (waiting_id, sent_id, sender)
}

#[tokio::test]
async fn upgraded_outbox_rows_default_notify_sender_to_true_and_silent_rows_round_trip() {
    let root = tempfile::tempdir().expect("store root");
    let path = root.path().join("machine_local.sqlite");
    let (waiting_id, sent_id, sender) = fill_pre_upgrade_store(&path).await;

    let mut store = MachineLocalStore::open(&path).await.expect("upgrade store");
    let mut outbox = MacOutbox::new(&mut store);

    // Every pre-upgrade row reads through the real reader with notify_sender = true.
    assert!(
        outbox
            .should_notify_sender(&sender, &waiting_id)
            .await
            .expect("waiting flag")
    );
    assert!(
        outbox
            .should_notify_sender(&sender, &sent_id)
            .await
            .expect("sent flag")
    );
    let claims = outbox
        .sent_without_answer()
        .await
        .expect("read in-flight claims");
    assert!(claims.corrupt_rows.is_empty());
    assert_eq!(claims.healthy.len(), 1);
    assert_eq!(claims.healthy[0].key.request_id, sent_id);
    assert!(claims.healthy[0].notify_sender);

    let claimed = outbox
        .claim_next_batch(FLUSH_AT, 16, FLUSH_AT, FLUSH_AT, &BTreeSet::new())
        .await
        .expect("claim waiting row");
    assert!(claimed.corrupt_rows.is_empty());
    assert_eq!(claimed.healthy.writes.len(), 1);
    assert_eq!(claimed.healthy.writes[0].request, waiting_id);
    assert!(claimed.healthy.writes[0].notify_sender);

    // A new Router-authored silent write persists notify_sender = false across reopen and cutoff.
    let silent_id: RequestId = id(20).parse().expect("silent id");
    let silent_item = NewOutboxItem {
        request: silent_id.clone(),
        caller: sender.clone(),
        payload: direct_payload(silent_id.as_str(), "parent", "Router notice"),
        flush_at_ms: FLUSH_AT,
        notify_sender: false,
    };
    assert_eq!(
        outbox
            .insert(&silent_item, CREATED_AT)
            .await
            .expect("insert silent"),
        OutboxInsert::Stored
    );
    store.close().await.expect("close upgraded store");

    let mut reopened = MachineLocalStore::open(&path)
        .await
        .expect("reopen upgraded store");
    let mut outbox = MacOutbox::new(&mut reopened);
    assert!(
        !outbox
            .should_notify_sender(&sender, &silent_id)
            .await
            .expect("silent flag after reopen")
    );
    let silent_claim = outbox
        .claim_next_batch(FLUSH_AT, 16, FLUSH_AT, FLUSH_AT, &BTreeSet::new())
        .await
        .expect("claim silent row");
    assert!(silent_claim.corrupt_rows.is_empty());
    assert_eq!(silent_claim.healthy.writes.len(), 1);
    assert_eq!(silent_claim.healthy.writes[0].request, silent_id);
    assert!(!silent_claim.healthy.writes[0].notify_sender);

    let ended = outbox
        .end_overdue_orphans(EXPIRES_AT, &BTreeSet::new())
        .await
        .expect("end overdue claims");
    assert!(ended.corrupt_rows.is_empty());
    let ended_silent = ended
        .healthy
        .iter()
        .find(|row| row.request_id == silent_id)
        .expect("ended silent row");
    assert!(!ended_silent.notify_sender);
    let ended_upgraded = ended
        .healthy
        .iter()
        .find(|row| row.request_id == waiting_id)
        .expect("ended upgraded row");
    assert!(ended_upgraded.notify_sender);
    reopened.close().await.expect("close reopened store");
}
