#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::super::{
    InboxDecision, InboxOfferExpiry, InboxRefusalReason, InboxStore, read_delivery,
    tests::{fixture_expiry, message},
};
use super::{
    DirectHandoff, DirectHandoffChange, HandoffCommit, HandoffReceiptState, InboxStoreError,
    NoticeAttemptId, NoticeRefusalReason,
};
use crate::{MachineLocalStore, RowCorruptionReason, WakeHandoff};
use uuid::Uuid;
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord, MessageRefusal},
};

const ARRIVAL: i64 = 1_000;

fn at(millis: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(millis).unwrap()
}

fn attempt() -> NoticeAttemptId {
    NoticeAttemptId::try_from("019f0000-0000-7000-8000-000000000011".to_owned()).unwrap()
}

async fn keep(store: &mut InboxStore, delivery: &MessageRecord) {
    store
        .record_delivery(
            delivery,
            InboxDecision::Accepted,
            ARRIVAL,
            fixture_expiry(ARRIVAL),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn reopening_a_refused_notice_keeps_its_owed_receipt_and_never_offers_or_shows_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let message = message(1);
    keep(&mut store, &message).await;
    let writing = DirectHandoff::Writing { attempt: attempt() };
    let refused = DirectHandoff::NoticeRefused {
        reason: NoticeRefusalReason::CannotSteer,
        receipt: HandoffReceiptState::Owed,
    };
    for (expected, next) in [(DirectHandoff::Waiting, writing), (writing, refused)] {
        let committed = store
            .compare_and_set_direct_handoffs(
                &message.target,
                &[DirectHandoffChange {
                    message_id: message.message_id.clone(),
                    expected,
                    next,
                }],
                at(ARRIVAL + 1),
            )
            .await
            .unwrap();
        assert_eq!(committed, HandoffCommit::Committed);
    }
    drop(store);

    let mut reopened = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let retained = reopened
        .scan_direct_handoffs()
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(
        retained
            .iter()
            .map(|row| (&row.message_id, row.handoff))
            .collect::<Vec<_>>(),
        [(&message.message_id, refused)]
    );
    assert!(
        reopened
            .scan_waiting_notice_handoffs()
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
    // The refusal still owes central its receipt, and the session never reads it.
    assert!(reopened.has_handoff_receipt_owed().await.unwrap());
    assert!(
        reopened
            .direct_inbox_messages(&message.target, 20)
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
    assert_eq!(
        reopened
            .message_for(&message.message_id)
            .await
            .unwrap()
            .expect_clean(),
        Some(message)
    );
}

#[tokio::test]
async fn inbox_page_is_recent_ordered_limited_and_notice_selection_only_returns_waiting_auto() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let expired = message(1);
    let waiting = message(2);
    let completed = message(3);
    let mut queued = message(4);
    if let MessageBody::Direct { delivery, .. } = &mut queued.body {
        *delivery = MessageDelivery::Queue;
    }
    for (row, arrival) in [
        (&expired, ARRIVAL),
        (&waiting, ARRIVAL + 1),
        (&completed, ARRIVAL + 2),
        (&queued, ARRIVAL + 3),
    ] {
        store
            .record_delivery(
                row,
                InboxDecision::Accepted,
                arrival,
                fixture_expiry(arrival),
            )
            .await
            .unwrap();
    }
    store
        .record_handoff(&completed.message_id, ARRIVAL + 3)
        .await
        .unwrap();
    let target = &waiting.target;
    let for_close = store
        .waiting_direct_handoffs_for(target)
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(
        for_close
            .into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        [
            expired.message_id.clone(),
            waiting.message_id.clone(),
            queued.message_id.clone()
        ]
    );
    let page = store
        .direct_inbox_messages(target, 2)
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(page, [queued.clone(), completed.clone()]);
    let page = store
        .direct_inbox_messages(target, 20)
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(page, [queued, completed, waiting.clone(), expired.clone()]);

    let rows = store
        .scan_waiting_notice_handoffs()
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(
        rows.into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        [expired.message_id, waiting.message_id]
    );
}

#[tokio::test]
async fn inbox_page_includes_only_accepted_wakes_for_the_recipient_in_arrival_order() {
    let root = tempfile::tempdir().unwrap();
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("inbox.sqlite"))
            .await
            .unwrap(),
    );
    let ordinary = message(1);
    let wake = |index| {
        let mut record = message(index);
        record.body = MessageBody::Wake {
            wake_id: "019f0000-0000-7000-8000-000000000066".parse().unwrap(),
            text: "full wake text".to_owned().try_into().unwrap(),
            delivery: Some(MessageDelivery::Auto),
            generation_guard: None,
        };
        record
    };
    let waiting = wake(2);
    let seen = wake(3);
    let refused = wake(4);
    let mut other = wake(5);
    other.target.session_id = "another-recipient".parse().unwrap();
    let refused_at_intake = wake(6);
    keep(&mut store, &ordinary).await;
    for (row, arrival, decision) in [
        (&waiting, ARRIVAL + 1, InboxDecision::Accepted),
        (&seen, ARRIVAL + 2, InboxDecision::Accepted),
        (&refused, ARRIVAL + 3, InboxDecision::Accepted),
        (&other, ARRIVAL + 4, InboxDecision::Accepted),
        (
            &refused_at_intake,
            ARRIVAL + 5,
            InboxDecision::Refused {
                reason: InboxRefusalReason::UnknownSession,
            },
        ),
    ] {
        store
            .record_delivery(
                row,
                decision,
                arrival,
                InboxOfferExpiry::SystemWithoutExpiry,
            )
            .await
            .unwrap();
    }
    let completed_at = at(ARRIVAL + 6);
    for (row, handoff) in [
        (
            &seen,
            WakeHandoff::Seen {
                completed_at,
                receipt: HandoffReceiptState::Recorded,
            },
        ),
        (
            &refused,
            WakeHandoff::Refused {
                reason: MessageRefusal::CannotSteer,
                receipt: HandoffReceiptState::Owed,
            },
        ),
    ] {
        assert_eq!(
            store
                .compare_and_set_wake_handoff(
                    &row.message_id,
                    &row.target,
                    WakeHandoff::Waiting,
                    handoff,
                    completed_at,
                )
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
    }
    let page = store
        .direct_inbox_messages(&ordinary.target, 10)
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(page, [seen, waiting, ordinary]);
}

#[tokio::test]
async fn inbox_page_keeps_messages_that_no_notice_reached_in_time() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let older_waiting = message(1);
    let expired_waiting = message(2);
    let not_seen = message(3);
    let writing_past_expiry = message(4);
    let not_known_past_expiry = message(5);
    let cutoff = ARRIVAL + 11;
    for (row, arrival, expires_at) in [
        (&older_waiting, ARRIVAL, ARRIVAL + 900_000),
        (&expired_waiting, ARRIVAL + 1, cutoff),
        (&not_seen, ARRIVAL + 2, ARRIVAL + 900_000),
        (&writing_past_expiry, ARRIVAL + 3, ARRIVAL + 8),
        (&not_known_past_expiry, ARRIVAL + 4, ARRIVAL + 9),
    ] {
        store
            .record_delivery(
                row,
                InboxDecision::Accepted,
                arrival,
                InboxOfferExpiry::DirectWithExpiry(at(expires_at)),
            )
            .await
            .unwrap();
    }
    for (row, next) in [
        (&not_seen, DirectHandoff::NotSeen { reason: None }),
        (
            &writing_past_expiry,
            DirectHandoff::Writing { attempt: attempt() },
        ),
    ] {
        let committed = store
            .compare_and_set_direct_handoffs(
                &row.target,
                &[DirectHandoffChange {
                    message_id: row.message_id.clone(),
                    expected: DirectHandoff::Waiting,
                    next,
                }],
                at(ARRIVAL + 5),
            )
            .await
            .unwrap();
        assert_eq!(committed, HandoffCommit::Committed);
    }
    store
        .record_handoff(&not_known_past_expiry.message_id, ARRIVAL + 5)
        .await
        .unwrap();
    let target = &older_waiting.target;

    // Every one is read, the newest first, whether or not its delivery window has passed.
    let readable = [
        not_known_past_expiry,
        writing_past_expiry,
        not_seen,
        expired_waiting,
        older_waiting.clone(),
    ];
    for limit in [3, 20] {
        let page = store
            .direct_inbox_messages(target, limit)
            .await
            .unwrap()
            .expect_clean();
        let expected: Vec<_> = readable.iter().take(limit).cloned().collect();
        assert_eq!(page, expected);
    }
    for message in &readable {
        let found = store
            .direct_inbox_message(target, &message.message_id)
            .await
            .unwrap()
            .expect_clean();
        assert_eq!(found.as_ref(), Some(message));
    }
}

#[tokio::test]
async fn current_pending_and_completed_direct_rows_have_distinct_reopen_meanings() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let waiting = message(1);
    let completed = message(2);
    let mut system = message(3);
    system.body = MessageBody::Notice { items: vec![] };
    let refused = message(4);
    keep(&mut store, &waiting).await;
    keep(&mut store, &completed).await;
    store
        .record_handoff(&completed.message_id, ARRIVAL + 1)
        .await
        .unwrap();
    store
        .record_delivery(
            &system,
            InboxDecision::Accepted,
            ARRIVAL,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
    store
        .record_delivery(
            &refused,
            InboxDecision::Refused {
                reason: InboxRefusalReason::UnknownSession,
            },
            ARRIVAL,
            fixture_expiry(ARRIVAL),
        )
        .await
        .unwrap();
    drop(store);

    let mut reopened = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let rows = reopened
        .scan_direct_handoffs()
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(
        rows.iter()
            .map(|row| (&row.message_id, row.handoff))
            .collect::<Vec<_>>(),
        [
            (&waiting.message_id, DirectHandoff::Waiting),
            (&completed.message_id, DirectHandoff::NotKnown),
        ]
    );
    assert_eq!(rows[0].expires_at, at(ARRIVAL + 900_000));
    assert_eq!(
        reopened
            .message_for(&completed.message_id)
            .await
            .unwrap()
            .expect_clean(),
        Some(completed)
    );
}

#[tokio::test]
async fn handover_batch_compares_every_row_before_writing_any_of_them() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let first = message(1);
    let second = message(2);
    keep(&mut store, &first).await;
    keep(&mut store, &second).await;
    let writing = DirectHandoff::Writing { attempt: attempt() };
    let mut changes = [
        DirectHandoffChange {
            message_id: first.message_id.clone(),
            expected: DirectHandoff::Waiting,
            next: writing,
        },
        DirectHandoffChange {
            message_id: second.message_id.clone(),
            expected: DirectHandoff::NotKnown,
            next: writing,
        },
    ];

    assert_eq!(
        store
            .compare_and_set_direct_handoffs(&first.target, &changes, at(ARRIVAL + 1))
            .await
            .unwrap(),
        HandoffCommit::ChangedSinceRead
    );
    assert_eq!(
        store
            .scan_direct_handoffs()
            .await
            .unwrap()
            .expect_clean()
            .into_iter()
            .map(|row| row.handoff)
            .collect::<Vec<_>>(),
        [DirectHandoff::Waiting, DirectHandoff::Waiting]
    );
    changes[1].expected = DirectHandoff::Waiting;
    let mut another = first.target.clone();
    another.session_id = "different".parse().unwrap();
    assert_eq!(
        store
            .compare_and_set_direct_handoffs(&another, &changes, at(ARRIVAL + 1))
            .await
            .unwrap(),
        HandoffCommit::ChangedSinceRead
    );
    assert!(matches!(
        store.compare_and_set_direct_handoffs(
            &first.target,
            &[changes[0].clone(), changes[0].clone()],
            at(ARRIVAL + 1),
        ).await,
        Err(InboxStoreError::DuplicateHandoffChange { message_id }) if message_id == first.message_id
    ));
    assert_eq!(
        store
            .compare_and_set_direct_handoffs(&first.target, &changes, at(ARRIVAL + 1))
            .await
            .unwrap(),
        HandoffCommit::Committed
    );
    drop(store);
    let mut reopened = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    assert_eq!(
        reopened
            .scan_direct_handoffs()
            .await
            .unwrap()
            .expect_clean()
            .into_iter()
            .map(|row| row.handoff)
            .collect::<Vec<_>>(),
        [writing, writing]
    );
}

#[tokio::test]
async fn a_corrupt_attempt_does_not_hide_another_valid_direct_row() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let valid = message(1);
    let corrupt = message(2);
    keep(&mut store, &valid).await;
    keep(&mut store, &corrupt).await;
    // Canonical spelling and variant, but version 4.
    let not_v7 = Uuid::parse_str("019f0000-0000-4000-8000-000000000011").unwrap();
    let update = serde_json::json!({
        "kind": "direct",
        "state": { "kind": "writing", "attempt": not_v7.hyphenated().to_string() }
    });
    sqlx::query(
        "UPDATE inbox_messages SET delivery_state_json = json_set(delivery_state_json, '$.handoff', json(?)) WHERE message_id = ?"
    )
    .bind(update.to_string())
    .bind(corrupt.message_id.as_str())
    .execute(store.store.connection_mut().await.unwrap())
    .await
    .unwrap();

    let scan = store.scan_direct_handoffs().await.unwrap();
    assert_eq!(scan.healthy.len(), 1);
    assert_eq!(scan.healthy[0].message_id, valid.message_id);
    assert_eq!(scan.corrupt_rows.len(), 1);
    assert_eq!(scan.corrupt_rows[0].key, corrupt.message_id.as_str());
    assert_eq!(
        scan.corrupt_rows[0].reason,
        RowCorruptionReason::InvalidJson
    );
}

#[tokio::test]
async fn owed_seen_is_independent_of_delivery_confirmation_and_sixty_day_retention() {
    let root = tempfile::tempdir().unwrap();
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
            .await
            .unwrap(),
    );
    let notice = message(1);
    keep(&mut store, &notice).await;
    let completed_at = at(ARRIVAL + 10);
    let seen = DirectHandoff::Seen {
        completed_at,
        receipt: HandoffReceiptState::Owed,
    };
    assert_eq!(
        store
            .compare_and_set_direct_handoffs(
                &notice.target,
                &[DirectHandoffChange {
                    message_id: notice.message_id.clone(),
                    expected: DirectHandoff::Waiting,
                    next: seen,
                }],
                completed_at
            )
            .await
            .unwrap(),
        HandoffCommit::Committed
    );
    assert_eq!(
        store.pending_receipts().await.unwrap().expect_clean().len(),
        1
    );
    store
        .mark_receipt_confirmed(&notice.message_id, ARRIVAL + 11)
        .await
        .unwrap();
    assert!(
        store
            .pending_receipts()
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
    assert_eq!(
        read_delivery(
            store.store.connection_mut().await.unwrap(),
            &notice.message_id
        )
        .await
        .unwrap()
        .unwrap()
        .direct_handoff(),
        Some(seen)
    );

    let sixty_days = ARRIVAL + 60 * 24 * 60 * 60 * 1_000;
    assert_eq!(
        store
            .prune_past_retention(sixty_days - 1)
            .await
            .unwrap()
            .expect_clean(),
        0
    );
    assert_eq!(
        store
            .prune_past_retention(sixty_days)
            .await
            .unwrap()
            .expect_clean(),
        1
    );
}

/// The recipient's custody asks for the messages it just handed over. It gets the direct ones
/// of that session, each once, and hears of a damaged row instead of losing the others.
#[tokio::test]
async fn direct_handoffs_among_returns_each_direct_row_of_the_session_once() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let own = message(1);
    let not_asked_for = message(2);
    let mut of_another = message(3);
    of_another.target.session_id = "another".parse().unwrap();
    let mut wake = message(4);
    wake.body = MessageBody::Wake {
        wake_id: "01890f2e-7b4c-7cc0-98c4-0000000000aa".parse().unwrap(),
        text: "check the build".to_owned().try_into().unwrap(),
        delivery: None,
        generation_guard: None,
    };
    let damaged = message(5);
    for delivery in [&own, &not_asked_for, &of_another, &damaged] {
        keep(&mut store, delivery).await;
    }
    store
        .record_delivery(
            &wake,
            InboxDecision::Accepted,
            ARRIVAL,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();
    sqlx::query("UPDATE inbox_messages SET delivery_state_json = '{' WHERE message_id = ?")
        .bind(damaged.message_id.as_str())
        .execute(store.store.connection_mut().await.unwrap())
        .await
        .unwrap();

    let scan = store
        .direct_handoffs_among(
            &own.target,
            &[
                own.message_id.clone(),
                own.message_id.clone(),
                of_another.message_id.clone(),
                wake.message_id.clone(),
                damaged.message_id.clone(),
                message(6).message_id,
            ],
        )
        .await
        .unwrap();

    let found: Vec<_> = scan.healthy.iter().map(|row| &row.message_id).collect();
    assert_eq!(found, [&own.message_id]);
    let reported: Vec<_> = scan.corrupt_rows.iter().map(|row| &row.key).collect();
    assert_eq!(reported, [damaged.message_id.as_str()]);
}
