//! Run the production projections, predicates and sort orders against the same mixed inbox.
use super::super::{
    DirectHandoff, HandoffReceiptState, HandoffState, InboxDecision, InboxOfferFamily,
    InboxRowState, ReceiptConfirmation, WakeHandoff, tests::message,
};
use super::{InboxRow, InboxStore};
use crate::{BoardNoticeHandoff, MachineLocalStore, RowCorruptionReason};
use serde_json::json;
use sqlx::{Execute, QueryBuilder, Row, Sqlite, SqliteConnection};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

fn key(number: i64) -> MessageId {
    format!("019f0000-0000-7000-8000-{number:012}")
        .parse()
        .unwrap()
}

fn board_notice() -> MessageRecord {
    let mut record = message(0);
    record.body = serde_json::from_value(json!({
        "kind": "notice",
        "items": [{
            "workspaceId": key(1), "threadId": key(2), "changeId": key(3), "position": 1,
            "item": {"kind": "post", "id": key(4)}, "actor": key(5), "event": {"kind": "posted"}
        }]
    }))
    .unwrap();
    record
}

fn wake_message() -> MessageRecord {
    let mut record = message(0);
    record.body = MessageBody::Wake {
        wake_id: key(6).as_str().parse().unwrap(),
        text: "check the build".to_owned().try_into().unwrap(),
        delivery: None,
        generation_guard: None,
    };
    record
}

async fn insert_range(
    connection: &mut SqliteConnection,
    range: std::ops::RangeInclusive<i64>,
    record: &MessageRecord,
    handoff: HandoffState,
    lifetime: Option<i64>,
) {
    let state = InboxRowState {
        decision: InboxDecision::Accepted,
        receipt: ReceiptConfirmation::Confirmed,
        handoff,
        target_generation: None,
        family: if lifetime.is_some() {
            InboxOfferFamily::Direct
        } else {
            InboxOfferFamily::System
        },
    };
    let inserted = sqlx::query(
        "WITH RECURSIVE ids(n) AS (VALUES(?) UNION ALL SELECT n+1 FROM ids WHERE n < ?),
             deliveries AS (SELECT n, printf('019f0000-0000-7000-8000-%012d', n) AS id FROM ids)
         INSERT INTO inbox_messages
            (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at)
         SELECT id, json_set(?, '$.messageId', id), ?, n, n, n + ? FROM deliveries",
    )
    .bind(*range.start())
    .bind(*range.end())
    .bind(serde_json::to_string(record).unwrap())
    .bind(serde_json::to_string(&state).unwrap())
    .bind(lifetime)
    .execute(connection)
    .await
    .unwrap();
    assert_eq!(
        inserted.rows_affected(),
        u64::try_from(range.count()).unwrap()
    );
}

async fn seed_history(connection: &mut SqliteConnection) {
    let mut other = message(0);
    other.target.session_id = "another-session".parse().unwrap();
    let seen = HandoffState::Direct {
        state: DirectHandoff::Seen {
            completed_at: Timestamp::from_timestamp_millis(8000).unwrap(),
            receipt: HandoffReceiptState::Recorded,
        },
    };
    let not_seen = HandoffState::Direct {
        state: DirectHandoff::NotSeen { reason: None },
    };
    insert_range(connection, 1..=475, &other, seen, Some(60_000)).await;
    insert_range(connection, 476..=500, &message(0), seen, Some(60_000)).await;
    insert_range(connection, 501..=2000, &other, not_seen, Some(60_000)).await;
    insert_range(connection, 2001..=3500, &message(0), not_seen, Some(60_000)).await;
    insert_range(
        connection,
        3501..=6500,
        &board_notice(),
        HandoffState::Completed,
        None,
    )
    .await;
    let mut wake = wake_message();
    wake.target = other.target;
    insert_range(
        connection,
        6501..=6700,
        &wake,
        HandoffState::Wake {
            state: WakeHandoff::Seen {
                completed_at: Timestamp::from_timestamp_millis(8000).unwrap(),
                receipt: HandoffReceiptState::Recorded,
            },
        },
        None,
    )
    .await;
}

async fn seed_active_work(connection: &mut SqliteConnection) {
    insert_range(
        connection,
        6701..=6703,
        &board_notice(),
        HandoffState::Pending,
        None,
    )
    .await;
    let mut other = message(0);
    other.target.session_id = "another-session".parse().unwrap();
    insert_range(
        connection,
        6704..=6705,
        &other,
        HandoffState::Direct {
            state: DirectHandoff::Waiting,
        },
        Some(90_000),
    )
    .await;
    let mut wake = wake_message();
    wake.target = other.target;
    insert_range(connection, 6706..=6706, &wake, HandoffState::Pending, None).await;
    sqlx::query("UPDATE inbox_messages SET delivery_state_json =
        json_set(delivery_state_json, '$.handoff.state.receipt.kind', 'owed', '$.receipt.kind', 'pending')
        WHERE message_id = ?")
        .bind(key(500).as_str()).execute(&mut *connection).await.unwrap();
    sqlx::query(
        "INSERT INTO inbox_messages
        (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at)
        VALUES (?, NULL, 'not json', 6707, 6707, NULL)",
    )
    .bind(key(6707).as_str())
    .execute(connection)
    .await
    .unwrap();
}

async fn assert_query_plans(connection: &mut SqliteConnection, target: &SessionRef) {
    let ids = serde_json::to_string(&[key(500), key(6707), key(8000)]).unwrap();
    let by_id = indexed_inbox_rows!(receipt_answer, ids).sql();
    let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
    explain.push(by_id.as_str());
    let plan: Vec<String> = explain
        .build()
        .bind(ids)
        .fetch_all(&mut *connection)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("detail"))
        .collect();
    eprintln!("receipt_answer: {plan:?}");
    assert!(
        plan.iter().any(|line| line.contains(
            "SEARCH inbox_messages USING INDEX sqlite_autoindex_inbox_messages_1 (message_id=?)"
        )) && !plan
            .iter()
            .any(|line| line.contains("SCAN inbox_messages") || line.contains("USE TEMP B-TREE")),
        "{plan:?}"
    );

    let recovery = indexed_inbox_rows!(direct_recovery).sql();
    let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
    explain.push(recovery.as_str());
    let plan: Vec<String> = explain
        .build()
        .fetch_all(&mut *connection)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("detail"))
        .collect();
    eprintln!("direct_recovery: {plan:?}");
    assert_eq!(plan, ["SCAN inbox_messages"]);

    let plans = [
        (
            "board_notice_handoffs",
            indexed_inbox_rows!(board_notice_handoffs).sql(),
        ),
        (
            "pending_handoffs",
            indexed_inbox_rows!(pending_handoffs).sql(),
        ),
        ("wake_handoffs", indexed_inbox_rows!(wake_handoffs).sql()),
        (
            "waiting_direct_notices",
            indexed_inbox_rows!(waiting_direct_notices).sql(),
        ),
        (
            "pending_receipts",
            indexed_inbox_rows!(pending_receipts).sql(),
        ),
        (
            "owed_handoff_receipts",
            indexed_inbox_rows!(owed_handoff_receipts).sql(),
        ),
        (
            "readable_direct_inbox",
            indexed_inbox_rows!(readable_direct_inbox, target, 40_i64, 0_i64).sql(),
        ),
        ("malformed_json", indexed_inbox_rows!(malformed_json).sql()),
    ];
    for (name, sql) in plans {
        let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
        explain.push(sql.as_str());
        let mut query = explain.build();
        let targeted = name == "readable_direct_inbox";
        if targeted {
            query = query
                .bind(target.machine_id.as_str())
                .bind(target.session_id.as_str())
                .bind(40_i64)
                .bind(0_i64);
        }
        let plan: Vec<String> = query
            .fetch_all(&mut *connection)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
        eprintln!("{name}: {plan:?}");
        let index = format!("USING INDEX inbox_messages_{name}");
        assert!(
            plan.iter().any(|line| line.contains(&index)
                && (!targeted || line.contains("SEARCH inbox_messages"))),
            "{name}: {plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(
                    |line| (line.starts_with("SCAN inbox_messages") && !line.contains(&index))
                        || line.contains("USE TEMP B-TREE")
                ),
            "{name}: {plan:?}"
        );
    }
}

#[tokio::test]
async fn mixed_inbox_uses_eight_indexes_and_preserves_custody_and_visibility() {
    let root = tempfile::tempdir().unwrap();
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("inbox.sqlite"))
            .await
            .unwrap(),
    );
    let target = message(0).target;
    seed_history(store.store.connection_mut().await.unwrap()).await;
    assert!(!store.has_handoff_receipt_owed().await.unwrap());
    seed_active_work(store.store.connection_mut().await.unwrap()).await;
    assert_query_plans(store.store.connection_mut().await.unwrap(), &target).await;

    let notices = store.scan_board_notice_handoffs().await.unwrap();
    assert_eq!(
        notices
            .healthy
            .into_iter()
            .map(|row| (row.message_id, row.handoff))
            .collect::<Vec<_>>(),
        (6701..=6703)
            .map(|n| (key(n), BoardNoticeHandoff::Waiting))
            .collect::<Vec<_>>()
    );
    let pending = store.pending_handoffs().await.unwrap();
    assert_eq!(
        pending
            .healthy
            .into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        (6701..=6706).map(key).collect::<Vec<_>>()
    );
    let waiting = store.scan_waiting_notice_handoffs().await.unwrap();
    assert_eq!(
        waiting
            .healthy
            .into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        [key(6704), key(6705)]
    );
    let unfinished = store.scan_unfinished_wake_handoffs().await.unwrap();
    assert_eq!(unfinished.healthy.len(), 1);
    assert_eq!(unfinished.healthy.first().unwrap().message_id, key(6706));
    // The startup scan must discard history inside SQLite, before Rust can
    // hide over-fetching by projecting only direct writes.
    let candidates = indexed_inbox_rows!(direct_recovery)
        .fetch_all(store.store.connection_mut().await.unwrap())
        .await
        .unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(
        candidates.first().unwrap().message_id,
        key(6707).as_str().as_bytes()
    );
    let recovery = store.scan_writing_direct_handoffs().await.unwrap();
    assert!(recovery.healthy.is_empty());
    let answer = store
        .receipt_answer_rows(&[&key(500), &key(6707), &key(8000), &key(500)])
        .await
        .unwrap();
    assert!(
        matches!(answer.healthy.as_slice(), [crate::InboxReceiptRow::Direct(row)] if row.message_id == key(500))
    );
    let wakes = store.scan_wake_handoffs().await.unwrap();
    assert_eq!(
        wakes
            .healthy
            .into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        (6501..=6700).chain([6706]).map(key).collect::<Vec<_>>()
    );
    let receipts = store.pending_receipts().await.unwrap();
    assert_eq!(
        receipts
            .healthy
            .into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        [key(500)]
    );
    assert!(store.has_handoff_receipt_owed().await.unwrap());
    for faults in [
        notices.corrupt_rows,
        pending.corrupt_rows,
        waiting.corrupt_rows,
        unfinished.corrupt_rows,
        recovery.corrupt_rows,
        answer.corrupt_rows,
        wakes.corrupt_rows,
        receipts.corrupt_rows,
    ] {
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].key, key(6707).as_str());
        assert_eq!(faults[0].reason, RowCorruptionReason::InvalidJson);
    }

    // More than a full chunk of damaged messages precedes the newest readable entry.
    let mut unread = message(0);
    if let MessageBody::Direct { delivery, .. } = &mut unread.body {
        *delivery = MessageDelivery::Queue;
    }
    insert_range(
        store.store.connection_mut().await.unwrap(),
        6708..=6750,
        &unread,
        HandoffState::Pending,
        Some(1),
    )
    .await;
    // Rust-invalid but JSON-valid rows for this session and a different one.
    sqlx::query(
        "UPDATE inbox_messages SET expires_at = 'invalid'
         WHERE message_id BETWEEN ? AND ? OR message_id = ?",
    )
    .bind(key(6709).as_str())
    .bind(key(6750).as_str())
    .bind(key(6704).as_str())
    .execute(store.store.connection_mut().await.unwrap())
    .await
    .unwrap();
    let page = store.direct_inbox_messages(&target, 20).await.unwrap();
    assert_eq!(
        page.healthy
            .into_iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        [6708]
            .into_iter()
            .chain((3482..=3500).rev())
            .map(key)
            .collect::<Vec<_>>()
    );
    assert_eq!(page.corrupt_rows.len(), 43);
    assert_eq!(page.corrupt_rows[0].key, key(6707).as_str());
    assert_eq!(page.corrupt_rows[1].key, key(6750).as_str());
    assert_eq!(page.corrupt_rows[1].field, "expires_at");
    let empty = store.direct_inbox_messages(&target, 0).await.unwrap();
    assert!(empty.healthy.is_empty());
    assert_eq!(empty.corrupt_rows, page.corrupt_rows[..1]);
}

#[tokio::test]
async fn recovery_reports_unknown_handoffs_and_wake_scan_keeps_unknown_wake_states() {
    let root = tempfile::tempdir().unwrap();
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("recovery.sqlite"))
            .await
            .unwrap(),
    );
    seed_history(store.store.connection_mut().await.unwrap()).await;
    for (n, handoff) in [
        (1, json!({"kind":"unknown"})),
        (2, json!({"kind":"direct","state":{"kind":"unknown"}})),
        (
            3501,
            json!({"kind":"boardNotice","state":{"kind":"unknown"}}),
        ),
        (6501, json!({"kind":"wake","state":{"kind":"unknown"}})),
        (6502, json!({"kind":"wake","state":{}})),
    ] {
        sqlx::query(
            "UPDATE inbox_messages SET delivery_state_json =
            json_set(delivery_state_json,'$.handoff',json(?)) WHERE message_id=?",
        )
        .bind(handoff.to_string())
        .bind(key(n).as_str())
        .execute(store.store.connection_mut().await.unwrap())
        .await
        .unwrap();
    }
    let recovery = store.scan_writing_direct_handoffs().await.unwrap();
    let wakes = store.scan_unfinished_wake_handoffs().await.unwrap();
    assert!(recovery.healthy.is_empty());
    assert!(wakes.healthy.is_empty());
    let faults = |rows: Vec<crate::RowCorruption>| {
        rows.into_iter()
            .map(|fault| fault.key)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        faults(recovery.corrupt_rows),
        [1, 2, 3501, 6501, 6502]
            .into_iter()
            .map(|n| key(n).to_string())
            .collect()
    );
    assert_eq!(
        faults(wakes.corrupt_rows),
        [6501, 6502]
            .into_iter()
            .map(|n| key(n).to_string())
            .collect()
    );
}

#[tokio::test]
async fn reading_the_inbox_searches_its_index_at_every_size() {
    let target = message(0).target;
    for unseen in [100_i64, 5_000] {
        let root = tempfile::tempdir().unwrap();
        let mut store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("inbox.sqlite"))
                .await
                .unwrap(),
        );
        insert_range(
            store.store.connection_mut().await.unwrap(),
            1..=unseen,
            &message(0),
            HandoffState::Direct {
                state: DirectHandoff::NotSeen {
                    reason: Some(crate::NotSeenReason::SessionClosed),
                },
            },
            Some(60_000),
        )
        .await;
        sqlx::query("ANALYZE")
            .execute(store.store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let sql = indexed_inbox_rows!(readable_direct_inbox, target, 40_i64, 0_i64).sql();
        let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
        explain.push(sql.as_str());
        let plan: Vec<String> = explain
            .build()
            .bind(target.machine_id.as_str())
            .bind(target.session_id.as_str())
            .bind(40_i64)
            .bind(0_i64)
            .fetch_all(store.store.connection_mut().await.unwrap())
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
        let [step] = plan.as_slice() else {
            panic!("{unseen} rows: {plan:?}");
        };
        assert!(
            step.starts_with(
                "SEARCH inbox_messages USING INDEX inbox_messages_readable_direct_inbox"
            ),
            "{unseen} rows: {plan:?}"
        );
        let page = store.direct_inbox_messages(&target, 20).await.unwrap();
        assert!(page.corrupt_rows.is_empty());
        assert_eq!(
            page.healthy
                .into_iter()
                .map(|row| row.message_id)
                .collect::<Vec<_>>(),
            (unseen - 19..=unseen).rev().map(key).collect::<Vec<_>>()
        );
    }
}

#[tokio::test]
async fn close_seeks_only_this_sessions_waiting_rows_after_a_filled_upgrade() {
    use sqlx::{Connection, migrate::Migrator, sqlite::SqliteConnectOptions};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let mut work = Vec::new();
    for unrelated in [100_i64, 5_000] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("machine_local.sqlite");
        let mut old = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
        let migrations = sqlx::migrate!("./migrations");
        let before = Migrator::with_migrations(
            migrations
                .iter()
                .filter(|migration| migration.version <= 20261225000000)
                .cloned()
                .collect(),
        );
        assert_eq!(before.iter().count(), 13);
        before.run(&mut old).await.unwrap();

        let own = message(0);
        let mut other = own.clone();
        other.target.session_id = "other-session".parse().unwrap();
        insert_range(
            &mut old,
            1..=unrelated,
            &other,
            HandoffState::Pending,
            Some(60_000),
        )
        .await;
        insert_range(
            &mut old,
            10_001..=10_000 + unrelated,
            &own,
            HandoffState::Direct {
                state: DirectHandoff::NotSeen { reason: None },
            },
            Some(60_000),
        )
        .await;
        insert_range(
            &mut old,
            20_001..=20_001,
            &own,
            HandoffState::Pending,
            Some(60_000),
        )
        .await;
        insert_range(
            &mut old,
            20_002..=20_002,
            &own,
            HandoffState::Direct {
                state: DirectHandoff::Waiting,
            },
            Some(60_000),
        )
        .await;
        old.close().await.unwrap();

        let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
        let target = own.target;
        let sql = indexed_inbox_rows!(waiting_direct_by_recipient, target).sql();
        let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
        explain.push(sql.as_str());
        let plan: Vec<String> = explain
            .build()
            .bind(target.machine_id.as_str())
            .bind(target.session_id.as_str())
            .fetch_all(store.store.connection_mut().await.unwrap())
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
        assert!(
            plan.iter().any(|step| step.starts_with(
                "SEARCH inbox_messages USING INDEX inbox_messages_waiting_direct_by_recipient"
            )),
            "{plan:?}"
        );
        assert!(
            plan.iter()
                .all(|step| !step.contains("TEMP B-TREE") && !step.starts_with("SCAN ")),
            "{plan:?}"
        );
        let counter = Arc::new(AtomicUsize::new(0));
        let steps = counter.clone();
        store
            .store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                steps.fetch_add(1, Ordering::Relaxed);
                true
            });
        let rows = store
            .waiting_direct_handoffs_for(&target)
            .await
            .unwrap()
            .expect_clean();
        assert_eq!(
            rows.iter()
                .map(|row| row.message_id.clone())
                .collect::<Vec<_>>(),
            [key(20_001), key(20_002)]
        );
        let changes: Vec<_> = rows
            .into_iter()
            .map(|row| crate::DirectHandoffChange {
                message_id: row.message_id,
                expected: DirectHandoff::Waiting,
                next: DirectHandoff::NotSeen {
                    reason: Some(crate::NotSeenReason::SessionClosed),
                },
            })
            .collect();
        let result = store
            .compare_and_set_direct_handoffs(
                &target,
                &changes,
                Timestamp::from_timestamp_millis(21_000).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(result, crate::HandoffCommit::Committed);
        assert!(
            store
                .waiting_direct_handoffs_for(&target)
                .await
                .unwrap()
                .expect_clean()
                .is_empty()
        );
        store
            .store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        let used = counter.load(Ordering::Relaxed);
        assert!(used > 0);
        eprintln!(
            "close waiting direct rows, {unrelated} unrelated waits and {unrelated} prior cutoffs, {used} steps, {plan:?}"
        );
        work.push(used);
        // The upgrade and the drain preserve history and leave the other recipient alone.
        for id in [key(10_001), key(20_001), key(20_002)] {
            let record = store
                .direct_inbox_message(&target, &id)
                .await
                .unwrap()
                .expect_clean()
                .unwrap();
            assert_eq!(record.message_id, id);
        }
        assert_eq!(
            store
                .waiting_direct_handoffs_for(&other.target)
                .await
                .unwrap()
                .expect_clean()
                .len(),
            usize::try_from(unrelated).unwrap()
        );
    }
    assert!(work[1] < 2 * work[0], "{work:?}");
}
