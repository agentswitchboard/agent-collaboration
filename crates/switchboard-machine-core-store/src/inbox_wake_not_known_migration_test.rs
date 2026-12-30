//! Filled-store upgrade proof for migration `20261226000000_wake_not_known_owes_receipt.sql`
//! and re-offer receipt reset on `WakeHandoff::NotKnown`.
use super::{MACHINE_LOCAL_DATABASE, MachineLocalStore, assert_current_migrations_without_secrets};
use crate::{
    BoardNoticeHandoff, DirectHandoff, HandoffCommit, HandoffReceiptState, InboxDecision,
    InboxOfferExpiry, InboxReceiptRow, InboxStore, NoticeAttemptId, RecordDelivery, WakeHandoff,
};
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use std::borrow::Cow;
use workspace_ids::{MachineId, MessageId, SessionRef, WakeId};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

const NEW_MIGRATION: i64 = 20261226000000;
const ARRIVAL: i64 = 1_795_000_000_000;

fn msg_id(n: u16) -> MessageId {
    format!("019f0000-0000-7000-8000-{n:012x}").parse().unwrap()
}

fn wake_record(n: u16, target: &SessionRef, wake_id: &WakeId, at: Timestamp) -> MessageRecord {
    MessageRecord::queued_central(
        msg_id(n),
        target.clone(),
        MessageBody::Wake {
            wake_id: wake_id.clone(),
            text: "wake body".to_owned().try_into().unwrap(),
            delivery: Some(MessageDelivery::Auto),
            generation_guard: None,
        },
        at,
    )
}

#[tokio::test]
async fn filled_store_upgrade_sets_owed_receipt_only_on_legacy_wake_not_known_rows() {
    let at = Timestamp::from_timestamp_millis(ARRIVAL).unwrap();
    let machine: MachineId = "019f0000-0000-7000-8000-0000000000a1".parse().unwrap();
    let target = SessionRef {
        machine_id: machine.clone(),
        session_id: "sess-upgrade".parse().unwrap(),
    };
    let wake_id: WakeId = "019f0000-0000-7000-8000-0000000000a2".parse().unwrap();
    let attempt = NoticeAttemptId::mint(at);
    let attempt_str: String = attempt.into();
    let completed_str = at.to_rfc3339();

    let wake_msg = |n: u16| serde_json::to_string(&wake_record(n, &target, &wake_id, at)).unwrap();
    let direct_msg = |n: u16| {
        serde_json::to_string(&MessageRecord::queued_central(
            msg_id(n),
            target.clone(),
            MessageBody::Direct {
                body: "direct body".to_owned().try_into().unwrap(),
                delivery: MessageDelivery::Auto,
                reply_to: None,
            },
            at,
        ))
        .unwrap()
    };
    let notice_msg = |n: u16| {
        let body: MessageBody = serde_json::from_value(serde_json::json!({
            "kind": "notice",
            "items": [{
                "workspaceId": "01890f2e-7b4c-7cc0-98c6-000000000001",
                "threadId": "01890f2e-7b4c-7cc0-98c6-000000000002",
                "changeId": format!("01890f2e-7b4c-7cc0-98c7-{n:012x}"),
                "position": u64::from(n) + 1,
                "item": {"kind": "post", "id": format!("01890f2e-7b4c-7cc0-98c8-{n:012x}")},
                "actor": "01890f2e-7b4c-7cc0-98c6-000000000003",
                "event": {"kind": "posted"},
            }],
        }))
        .unwrap();
        serde_json::to_string(&MessageRecord::queued_central(
            msg_id(n),
            target.clone(),
            body,
            at,
        ))
        .unwrap()
    };

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let mut old = SqliteConnection::connect_with(&options).await.unwrap();
    let previous = Migrator {
        migrations: Cow::Owned(
            super::super::MIGRATOR
                .iter()
                .filter(|m| m.version < NEW_MIGRATION)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert_eq!(previous.iter().count(), 14);
    previous.run(&mut old).await.unwrap();

    let legacy_wake_nk = msg_id(1);
    let damaged_ids = [
        msg_id(19),
        msg_id(20),
        msg_id(21),
        msg_id(22),
        msg_id(23),
        msg_id(24),
    ];
    let rows: Vec<(MessageId, Option<String>, String, Option<i64>)> = vec![
        (
            legacy_wake_nk.clone(),
            Some(wake_msg(1)),
            r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"wake","state":{"kind":"notKnown"}},"family":"system","target_generation":3}"#.to_owned(),
            None,
        ),
        (msg_id(2), Some(wake_msg(2)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"pending"},"family":"system"}"#.to_owned(), None),
        (msg_id(3), Some(wake_msg(3)), format!(r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"confirmed"}},"handoff":{{"kind":"wake","state":{{"kind":"writing","attempt":"{attempt_str}"}}}},"family":"system"}}"#), None),
        (msg_id(4), Some(wake_msg(4)), format!(r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"confirmed"}},"handoff":{{"kind":"wake","state":{{"kind":"seen","completedAt":"{completed_str}","receipt":{{"kind":"owed"}}}}}},"family":"system"}}"#), None),
        (msg_id(5), Some(wake_msg(5)), format!(r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"confirmed"}},"handoff":{{"kind":"wake","state":{{"kind":"seen","completedAt":"{completed_str}","receipt":{{"kind":"recorded"}}}}}},"family":"system"}}"#), None),
        (msg_id(6), Some(wake_msg(6)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"wake","state":{"kind":"refused","reason":"cannotSteer","receipt":{"kind":"owed"}}},"family":"system"}"#.to_owned(), None),
        (msg_id(7), Some(wake_msg(7)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"wake","state":{"kind":"refused","reason":"unknownSession","receipt":{"kind":"recorded"}}},"family":"system"}"#.to_owned(), None),
        (msg_id(8), Some(direct_msg(8)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"pending"},"family":"direct"}"#.to_owned(), Some(ARRIVAL + 900_000)),
        (msg_id(9), Some(direct_msg(9)), format!(r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"confirmed"}},"handoff":{{"kind":"direct","state":{{"kind":"writing","attempt":"{attempt_str}"}}}},"family":"direct"}}"#), Some(ARRIVAL + 900_000)),
        (msg_id(10), Some(direct_msg(10)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"direct","state":{"kind":"notKnown"}},"family":"direct"}"#.to_owned(), Some(ARRIVAL + 900_000)),
        (msg_id(11), Some(direct_msg(11)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"direct","state":{"kind":"notSeen"}},"family":"direct"}"#.to_owned(), Some(ARRIVAL + 900_000)),
        (msg_id(12), Some(direct_msg(12)), format!(r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"confirmed"}},"handoff":{{"kind":"direct","state":{{"kind":"seen","completedAt":"{completed_str}","receipt":{{"kind":"recorded"}}}}}},"family":"direct"}}"#), Some(ARRIVAL + 900_000)),
        (msg_id(13), Some(direct_msg(13)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"direct","state":{"kind":"noticeRefused","reason":"cannotSteer","receipt":{"kind":"recorded"}}},"family":"direct"}"#.to_owned(), Some(ARRIVAL + 900_000)),
        (msg_id(14), Some(notice_msg(14)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"pending"},"family":"system"}"#.to_owned(), None),
        (msg_id(15), Some(notice_msg(15)), format!(r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"confirmed"}},"handoff":{{"kind":"boardNotice","state":{{"kind":"writing","attempt":"{attempt_str}"}}}},"family":"system"}}"#), None),
        (msg_id(16), Some(notice_msg(16)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"boardNotice","state":{"kind":"notKnown"}},"family":"system"}"#.to_owned(), None),
        (msg_id(17), Some(notice_msg(17)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"completed"},"family":"system"}"#.to_owned(), None),
        (msg_id(18), None, r#"{"decision":{"kind":"refused","reason":"unknownSession"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"notRequired"},"family":"system"}"#.to_owned(), None),
        // Damaged rows of every kind: malformed JSON, empty text, JSON number, JSON array,
        // handoff as a string, state as a string.
        (damaged_ids[0].clone(), Some(wake_msg(19)), "{not json".to_owned(), None),
        (damaged_ids[1].clone(), Some(wake_msg(20)), String::new(), None),
        (damaged_ids[2].clone(), Some(wake_msg(21)), "42".to_owned(), None),
        (damaged_ids[3].clone(), Some(wake_msg(22)), "[1,2,3]".to_owned(), None),
        (damaged_ids[4].clone(), Some(wake_msg(23)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":"wake","family":"system"}"#.to_owned(), None),
        (damaged_ids[5].clone(), Some(wake_msg(24)), r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"confirmed"},"handoff":{"kind":"wake","state":"notKnown"},"family":"system"}"#.to_owned(), None),
    ];
    for (index, (id, msg_json, state_json, expires_at)) in rows.iter().enumerate() {
        let ts = ARRIVAL + i64::try_from(index).unwrap();
        sqlx::query(
            "INSERT INTO inbox_messages (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id.as_str())
        .bind(msg_json.as_deref())
        .bind(state_json.as_str())
        .bind(ts)
        .bind(ts)
        .bind(*expires_at)
        .execute(&mut old)
        .await
        .unwrap();
    }
    type SnapshotRow = (String, Option<String>, String, i64, i64, Option<i64>);
    let before: Vec<SnapshotRow> = sqlx::query_as(
        "SELECT message_id, message_json, delivery_state_json, created_at, updated_at, expires_at FROM inbox_messages ORDER BY message_id",
    )
    .fetch_all(&mut old)
    .await
    .unwrap();
    old.close().await.unwrap();

    let mut upgraded = MachineLocalStore::open(&path).await.unwrap();
    assert_current_migrations_without_secrets(&mut upgraded).await;
    let after: Vec<SnapshotRow> = sqlx::query_as(
        "SELECT message_id, message_json, delivery_state_json, created_at, updated_at, expires_at FROM inbox_messages ORDER BY message_id",
    )
    .fetch_all(upgraded.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(before.len(), after.len());
    for (b, a) in before.iter().zip(&after) {
        if b.0 == legacy_wake_nk.as_str() {
            assert_eq!((&b.0, &b.1, b.3, b.4, b.5), (&a.0, &a.1, a.3, a.4, a.5));
            assert_ne!(b.2, a.2);
        } else {
            assert_eq!(b, a, "non-target row {} must not change", b.0);
        }
    }

    let mut inbox = InboxStore::new(upgraded);
    let wake_scan = inbox.scan_wake_handoffs().await.unwrap();
    let corrupt_keys: Vec<_> = wake_scan
        .corrupt_rows
        .iter()
        .map(|row| row.key.as_str())
        .collect();
    // Malformed JSON, empty text, and wake-tagged string state enter the wake scan and are
    // reported without hiding any healthy row.
    assert!(
        corrupt_keys.contains(&damaged_ids[0].as_str()),
        "{corrupt_keys:?}"
    );
    assert!(
        corrupt_keys.contains(&damaged_ids[1].as_str()),
        "{corrupt_keys:?}"
    );
    assert!(
        corrupt_keys.contains(&damaged_ids[5].as_str()),
        "{corrupt_keys:?}"
    );
    let migrated_wake = wake_scan
        .healthy
        .iter()
        .find(|row| row.message_id == legacy_wake_nk)
        .expect("migrated wake row must decode");
    assert_eq!(
        migrated_wake.handoff,
        WakeHandoff::NotKnown {
            receipt: HandoffReceiptState::Owed
        }
    );
    assert!(migrated_wake.delivery_receipt_confirmed);
    assert_eq!(migrated_wake.target_generation, Some(3));
    assert_eq!(wake_scan.healthy.len(), 7);

    assert!(inbox.has_handoff_receipt_owed().await.unwrap());
    let owed = inbox.owed_handoff_receipts().await.unwrap().expect_clean();
    let owed_ids: Vec<_> = owed
        .iter()
        .filter_map(|row| match row {
            InboxReceiptRow::Wake(w) => Some(w.message_id.clone()),
            InboxReceiptRow::Direct(_) | InboxReceiptRow::Decision { .. } => None,
        })
        .collect();
    assert_eq!(owed_ids, [legacy_wake_nk.clone(), msg_id(4), msg_id(6)]);

    let direct_scan = inbox
        .direct_handoffs_among(&target, &[msg_id(10)])
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(direct_scan.len(), 1);
    assert_eq!(direct_scan[0].handoff, DirectHandoff::NotKnown);

    let board_scan = inbox.scan_board_notice_handoffs().await.unwrap();
    assert!(
        board_scan
            .healthy
            .iter()
            .any(|row| row.message_id == msg_id(14) && row.handoff == BoardNoticeHandoff::Waiting)
    );
    assert!(board_scan.healthy.iter().any(|row| {
        row.message_id == msg_id(15) && matches!(row.handoff, BoardNoticeHandoff::Writing { .. })
    }));
    // Board notice `notKnown` is finished (excluded from the unfinished scan) and decodes cleanly.
    assert!(
        inbox
            .message_for(&msg_id(16))
            .await
            .unwrap()
            .expect_clean()
            .is_some()
    );

    let sixty_days = ARRIVAL + 60 * 24 * 60 * 60 * 1_000 + 100;
    let _ = inbox.prune_past_retention(sixty_days).await.unwrap();
    let still_owed = inbox.owed_handoff_receipts().await.unwrap().expect_clean();
    assert!(
        still_owed
            .iter()
            .any(|row| matches!(row, InboxReceiptRow::Wake(w) if w.message_id == legacy_wake_nk))
    );
}

#[tokio::test]
async fn reoffering_a_recorded_not_known_wake_for_a_higher_generation_resets_receipt_to_owed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut inbox = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let at = Timestamp::from_timestamp_millis(ARRIVAL).unwrap();
    let target = SessionRef {
        machine_id: "019f0000-0000-7000-8000-0000000000a1".parse().unwrap(),
        session_id: "sess-reoffer".parse().unwrap(),
    };
    let wake_id: WakeId = "019f0000-0000-7000-8000-0000000000a2".parse().unwrap();
    let record = wake_record(50, &target, &wake_id, at);

    assert_eq!(
        inbox
            .record_delivery_with_generation(
                &record,
                InboxDecision::Accepted,
                ARRIVAL,
                InboxOfferExpiry::SystemWithoutExpiry,
                Some(1),
            )
            .await
            .unwrap(),
        RecordDelivery::Inserted
    );
    assert_eq!(
        inbox
            .compare_and_set_wake_handoff(
                &record.message_id,
                &target,
                WakeHandoff::Waiting,
                WakeHandoff::NotKnown {
                    receipt: HandoffReceiptState::Recorded,
                },
                at,
            )
            .await
            .unwrap(),
        HandoffCommit::Committed
    );
    assert!(!inbox.has_handoff_receipt_owed().await.unwrap());

    assert_eq!(
        inbox
            .record_delivery_with_generation(
                &record,
                InboxDecision::Accepted,
                ARRIVAL + 10,
                InboxOfferExpiry::SystemWithoutExpiry,
                Some(2),
            )
            .await
            .unwrap(),
        RecordDelivery::Upgraded {
            decision: InboxDecision::Accepted,
        }
    );
    let rows = inbox.scan_wake_handoffs().await.unwrap().expect_clean();
    assert_eq!(
        rows[0].handoff,
        WakeHandoff::NotKnown {
            receipt: HandoffReceiptState::Owed
        }
    );
    assert!(inbox.has_handoff_receipt_owed().await.unwrap());
}

#[tokio::test]
async fn reoffered_wake_in_a_newer_generation_updates_target_generation_and_withholds_stale_receipts()
 {
    let at = Timestamp::from_timestamp_millis(ARRIVAL).unwrap();
    let machine: MachineId = "019f0000-0000-7000-8000-0000000000c1".parse().unwrap();
    let target = SessionRef {
        machine_id: machine.clone(),
        session_id: "sess-gen-reoffer".parse().unwrap(),
    };
    let wake_id: WakeId = "019f0000-0000-7000-8000-0000000000c2".parse().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut inbox = InboxStore::new(
        MachineLocalStore::open(&dir.path().join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap(),
    );

    let cases: &[(u16, WakeHandoff)] = &[
        (
            0x201,
            WakeHandoff::Seen {
                completed_at: at,
                receipt: HandoffReceiptState::Recorded,
            },
        ),
        (
            0x202,
            WakeHandoff::Refused {
                reason: workspace_model::central_mail::MessageRefusal::CannotSteer,
                receipt: HandoffReceiptState::Recorded,
            },
        ),
        (
            0x203,
            WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Recorded,
            },
        ),
    ];

    for (suffix, final_state) in cases {
        let record = wake_record(*suffix, &target, &wake_id, at);
        let id = record.message_id.clone();
        assert_eq!(
            inbox
                .record_delivery_with_generation(
                    &record,
                    InboxDecision::Accepted,
                    ARRIVAL,
                    InboxOfferExpiry::SystemWithoutExpiry,
                    Some(1),
                )
                .await
                .unwrap(),
            RecordDelivery::Inserted
        );
        assert!(
            inbox
                .mark_receipt_confirmed_for_generation(&id, Some(1), ARRIVAL + 1)
                .await
                .unwrap()
        );
        let attempt = NoticeAttemptId::mint(at);
        assert_eq!(
            inbox
                .compare_and_set_wake_handoff(
                    &id,
                    &target,
                    WakeHandoff::Waiting,
                    WakeHandoff::Writing { attempt },
                    at,
                )
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
        assert_eq!(
            inbox
                .compare_and_set_wake_handoff(
                    &id,
                    &target,
                    WakeHandoff::Writing { attempt },
                    *final_state,
                    at,
                )
                .await
                .unwrap(),
            HandoffCommit::Committed
        );

        assert_eq!(
            inbox
                .record_delivery_with_generation(
                    &record,
                    InboxDecision::Accepted,
                    ARRIVAL + 10,
                    InboxOfferExpiry::SystemWithoutExpiry,
                    Some(2),
                )
                .await
                .unwrap(),
            RecordDelivery::Upgraded {
                decision: InboxDecision::Accepted,
            }
        );
        assert_eq!(
            inbox
                .record_delivery_with_generation(
                    &record,
                    InboxDecision::Accepted,
                    ARRIVAL + 11,
                    InboxOfferExpiry::SystemWithoutExpiry,
                    Some(1),
                )
                .await
                .unwrap(),
            RecordDelivery::Duplicate
        );

        // A stale gen-1 Delivered confirmation cannot confirm the gen-2 offer; pending_receipts
        // carries generation 2 and owed_handoff_receipts already carries generation 2 (never 1).
        assert!(
            !inbox
                .mark_receipt_confirmed_for_generation(&id, Some(1), ARRIVAL + 11)
                .await
                .unwrap()
        );
        let pending = inbox.pending_receipts().await.unwrap().expect_clean();
        let pending_row = pending
            .iter()
            .find(|row| row.message_id == id)
            .expect("re-offered wake must re-enter pending_receipts for gen 2");
        assert_eq!(pending_row.target_generation, Some(2));
        let owed_before = inbox.owed_handoff_receipts().await.unwrap().expect_clean();
        let wake_before = owed_before
            .iter()
            .find_map(|row| match row {
                InboxReceiptRow::Wake(w) if w.message_id == id => Some(w),
                InboxReceiptRow::Wake(_)
                | InboxReceiptRow::Direct(_)
                | InboxReceiptRow::Decision { .. } => None,
            })
            .expect("re-offered wake must owe its receipt under gen 2");
        assert_eq!(wake_before.target_generation, Some(2));

        // After gen-2 Delivered is confirmed, pending_receipts clears and owed_handoff_receipts
        // still carries target_generation Some(2).
        assert!(
            inbox
                .mark_receipt_confirmed_for_generation(&id, Some(2), ARRIVAL + 12)
                .await
                .unwrap()
        );
        let pending_after = inbox.pending_receipts().await.unwrap().expect_clean();
        assert!(!pending_after.iter().any(|row| row.message_id == id));
        let after = inbox.owed_handoff_receipts().await.unwrap().expect_clean();
        let wake_row = after
            .iter()
            .find_map(|row| match row {
                InboxReceiptRow::Wake(w) if w.message_id == id => Some(w),
                InboxReceiptRow::Wake(_)
                | InboxReceiptRow::Direct(_)
                | InboxReceiptRow::Decision { .. } => None,
            })
            .expect("re-offered wake must owe its receipt after gen-2 Delivered confirmation");
        assert_eq!(wake_row.target_generation, Some(2));
        assert!(matches!(
            wake_row.handoff,
            WakeHandoff::Seen {
                receipt: HandoffReceiptState::Owed,
                ..
            } | WakeHandoff::Refused {
                receipt: HandoffReceiptState::Owed,
                ..
            } | WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            }
        ));
    }

    // A wake refused at intake in gen 1 and accepted on re-offer in gen 2 is replaced with
    // generation 2 and Waiting handoff.
    let refused_record = wake_record(0x204, &target, &wake_id, at);
    let refused_id = refused_record.message_id.clone();
    assert_eq!(
        inbox
            .record_delivery_with_generation(
                &refused_record,
                InboxDecision::Refused {
                    reason: crate::InboxRefusalReason::SessionClosed,
                },
                ARRIVAL,
                InboxOfferExpiry::SystemWithoutExpiry,
                Some(1),
            )
            .await
            .unwrap(),
        RecordDelivery::Inserted
    );
    assert_eq!(
        inbox
            .record_delivery_with_generation(
                &refused_record,
                InboxDecision::Accepted,
                ARRIVAL + 20,
                InboxOfferExpiry::SystemWithoutExpiry,
                Some(2),
            )
            .await
            .unwrap(),
        RecordDelivery::Upgraded {
            decision: InboxDecision::Accepted,
        }
    );
    let scan = inbox.scan_wake_handoffs().await.unwrap().expect_clean();
    let upgraded = scan
        .iter()
        .find(|row| row.message_id == refused_id)
        .expect("upgraded wake must be Waiting for handover");
    assert_eq!(upgraded.handoff, WakeHandoff::Waiting);
    assert_eq!(upgraded.target_generation, Some(2));
}
