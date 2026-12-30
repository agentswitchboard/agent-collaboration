//! Upgrade the v0.1.257 inbox in place. A damaged sender affects only that address.
use super::{MACHINE_LOCAL_DATABASE, MachineLocalStore, assert_current_migrations_without_secrets};
use crate::{InboxDecision, InboxOfferExpiry, InboxStore, RecordDelivery, RowCorruptionReason};
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use std::borrow::Cow;
use workspace_ids::SessionRef;
use workspace_model::{
    ResolvedSender, Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

#[tokio::test]
async fn filled_inbox_keeps_legacy_messages_and_isolates_unreadable_sender_metadata() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut old = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let shipped = Migrator {
        migrations: Cow::Owned(
            super::super::MIGRATOR
                .iter()
                .filter(|m| m.version <= 20261226000000)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert_eq!(shipped.iter().count(), 15);
    shipped.run(&mut old).await.unwrap();
    let target = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: "receiver".parse().unwrap(),
    };
    let arrival = 1_795_000_000_000_i64;
    let expiry = arrival + 60_000;
    let record = |index: u8| {
        MessageRecord::queued_central(
            format!("019f0000-0000-7000-8000-{index:012x}")
                .parse()
                .unwrap(),
            target.clone(),
            MessageBody::Direct {
                body: format!("body {index}").try_into().unwrap(),
                delivery: MessageDelivery::Auto,
                reply_to: None,
            },
            Timestamp::from_timestamp_millis(arrival).unwrap(),
        )
    };
    let legacy = record(1);
    sqlx::query("INSERT INTO inbox_messages(message_id,message_json,delivery_state_json,created_at,updated_at,expires_at) VALUES(?,?,?,?,?,?)")
        .bind(legacy.message_id.as_str()).bind(serde_json::to_string(&legacy).unwrap())
        .bind(r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"pending"},"family":"direct"}"#)
        .bind(arrival).bind(arrival).bind(expiry).execute(&mut old).await.unwrap();
    old.close().await.unwrap();

    let mut upgraded = MachineLocalStore::open(&path).await.unwrap();
    assert_current_migrations_without_secrets(&mut upgraded).await;
    let mut inbox = InboxStore::new(upgraded);
    let sender = ResolvedSender::Session {
        session: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
            session_id: "starter".parse().unwrap(),
        },
        display_name: None,
        machine_label: None,
    };
    let good = record(2);
    let bad = record(3);
    for message in [&good, &bad] {
        let status = inbox
            .record_delivery_with_sender(
                message,
                InboxDecision::Accepted,
                arrival,
                InboxOfferExpiry::DirectWithExpiry(
                    Timestamp::from_timestamp_millis(expiry).unwrap(),
                ),
                Some(1),
                Some(&sender),
            )
            .await
            .unwrap();
        assert_eq!(status, RecordDelivery::Inserted);
    }
    drop(inbox);
    let mut reopened = MachineLocalStore::open(&path).await.unwrap();
    sqlx::query("UPDATE inbox_messages SET resolved_sender_json='{' WHERE message_id=?")
        .bind(bad.message_id.as_str())
        .execute(reopened.connection_mut().await.unwrap())
        .await
        .unwrap();
    let mut inbox = InboxStore::new(reopened);
    let messages = inbox
        .direct_inbox_messages(&target, 10)
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(messages.len(), 3);
    for expected in [&legacy, &good, &bad] {
        assert!(messages.contains(expected));
    }
    let scan = inbox.resolved_senders(&messages).await.unwrap();
    assert_eq!(scan.healthy, [(good.message_id, sender)].into());
    assert_eq!(scan.corrupt_rows.len(), 1);
    assert_eq!(scan.corrupt_rows[0].key, bad.message_id.as_str());
    assert_eq!(
        scan.corrupt_rows[0].reason,
        RowCorruptionReason::InvalidJson
    );
    let exact = inbox
        .direct_inbox_message(&target, &legacy.message_id)
        .await
        .unwrap()
        .expect_clean()
        .unwrap();
    assert_eq!(exact, legacy);
    assert!(
        inbox
            .resolved_senders(&[exact])
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
}
