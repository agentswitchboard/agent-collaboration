//! The minute pass seeks the active index, independent of retained terminal history.
use super::super::super::inbox_board_notice_handoff::BoardNoticeWrite;
use super::*;
use crate::{BOARD_NOTICE_EXPIRY_MILLIS, NoticeAttemptId, sqlite_steps::count_sqlite_steps};
use sqlx::{Connection, migrate::Migrator, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn upgrading_the_last_release_preserves_all_four_notice_states() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine.sqlite");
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
            .filter(|m| m.version <= 20261228000001)
            .cloned()
            .collect(),
    );
    before.run(&mut old).await.unwrap();
    let attempt = NoticeAttemptId::mint(Timestamp::from_timestamp_millis(1234).unwrap());
    for (n, state) in [
        (1, HandoffState::Pending),
        (
            2,
            HandoffState::BoardNotice {
                state: BoardNoticeWrite::Writing { attempt },
            },
        ),
        (
            3,
            HandoffState::BoardNotice {
                state: BoardNoticeWrite::NotKnown,
            },
        ),
        (4, HandoffState::Completed),
    ] {
        insert_range(&mut old, n..=n, &board_notice(), state, None).await;
    }
    old.close().await.unwrap();
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let all = store
        .load_board_notice_handoffs_by_ids(&[key(4), key(2), key(3), key(1)])
        .await
        .unwrap()
        .expect_clean();
    assert_eq!(
        all.iter().map(|row| row.handoff).collect::<Vec<_>>(),
        [
            BoardNoticeHandoff::Waiting,
            BoardNoticeHandoff::Writing { attempt },
            BoardNoticeHandoff::NotKnown,
            BoardNoticeHandoff::Handed
        ]
    );
    assert_eq!(
        store
            .scan_board_notice_handoffs()
            .await
            .unwrap()
            .expect_clean(),
        all[..2]
    );
    assert_eq!(
        store
            .scan_board_notice_targets()
            .await
            .unwrap()
            .expect_clean()[0]
            .message_id,
        key(1)
    );
    let now = Timestamp::from_timestamp_millis(BOARD_NOTICE_EXPIRY_MILLIS + 5).unwrap();
    assert_eq!(
        store
            .expire_stale_board_notices(now)
            .await
            .unwrap()
            .expect_clean(),
        1
    );
    assert_eq!(
        store
            .scan_board_notice_handoffs()
            .await
            .unwrap()
            .expect_clean(),
        all[1..2]
    );
}

async fn assert_board_plans(connection: &mut SqliteConnection) {
    for through in [100_i64, i64::MAX] {
        let sql = indexed_inbox_rows!(board_notice_headers, through).sql();
        assert!(sql.as_str().contains("CAST(NULL AS BLOB)"));
        let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
        explain.push(sql.as_str());
        let plan: Vec<String> = explain
            .build()
            .bind(through)
            .fetch_all(&mut *connection)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get("detail"))
            .collect();
        eprintln!("board header through {through}: {plan:?}");
        assert!(
            plan.len() == 1
                && plan[0].starts_with(
                    "SEARCH inbox_messages USING INDEX inbox_messages_board_notice_handoffs"
                ),
            "{plan:?}"
        );
        // A NULL result alone would not catch JSON extraction from the table on each tick.
        let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN ");
        explain.push(sql.as_str());
        let program = explain
            .build()
            .bind(through)
            .fetch_all(&mut *connection)
            .await
            .unwrap();
        let table_root: i64 =
            sqlx::query_scalar("SELECT rootpage FROM sqlite_schema WHERE name='inbox_messages'")
                .fetch_one(&mut *connection)
                .await
                .unwrap();
        let payload_column: i64 = sqlx::query_scalar(
            "SELECT cid FROM pragma_table_info('inbox_messages') WHERE name='message_json'",
        )
        .fetch_one(&mut *connection)
        .await
        .unwrap();
        let table = program
            .iter()
            .find(|op| {
                op.get::<String, _>("opcode") == "OpenRead" && op.get::<i64, _>("p2") == table_root
            })
            .map(|op| op.get::<i64, _>("p1"));
        assert!(
            !program
                .iter()
                .any(|op| op.get::<String, _>("opcode") == "Column"
                    && Some(op.get::<i64, _>("p1")) == table
                    && op.get::<i64, _>("p2") == payload_column),
            "the minute pass read message_json"
        );
        let rows = indexed_inbox_rows!(board_notice_headers, through)
            .fetch_all(&mut *connection)
            .await
            .unwrap();
        assert!(rows.iter().all(|row| row.message_json.is_none()));
    }
    let ids = serde_json::to_string(&[key(20_001)]).unwrap();
    let sql = indexed_inbox_rows!(board_notice_ids, ids).sql();
    let mut explain = QueryBuilder::<Sqlite>::new("EXPLAIN QUERY PLAN ");
    explain.push(sql.as_str());
    let plan: Vec<String> = explain
        .build()
        .bind(ids)
        .fetch_all(connection)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("detail"))
        .collect();
    eprintln!("ready notice IDs: {plan:?}");
    assert!(plan.iter().any(|step| {
        step.contains("SEARCH inbox_messages USING INDEX sqlite_autoindex_inbox_messages_1")
    }));
    assert!(
        !plan
            .iter()
            .any(|step| step.contains("SCAN inbox_messages") || step.contains("TEMP B-TREE"))
    );
}

#[tokio::test]
async fn expired_history_adds_no_steps_to_minute_pass_or_ready_recipient_lookup() {
    let mut counts = Vec::new();
    for count in [100_i64, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine.sqlite"))
                .await
                .unwrap(),
        );
        let connection = store.store.connection_mut().await.unwrap();
        insert_range(
            connection,
            1..=count,
            &board_notice(),
            HandoffState::BoardNotice {
                state: BoardNoticeWrite::Expired,
            },
            None,
        )
        .await;
        insert_range(
            connection,
            20_000..=20_001,
            &board_notice(),
            HandoffState::Pending,
            None,
        )
        .await;
        assert_board_plans(connection).await;
        let now = Timestamp::from_timestamp_millis(BOARD_NOTICE_EXPIRY_MILLIS + 20_000).unwrap();
        let (expired, expiry) = count_sqlite_steps(
            &mut store,
            async |s| s.store.connection_mut().await,
            async |s| s.expire_stale_board_notices(now).await,
        )
        .await
        .unwrap();
        assert_eq!(expired.unwrap().expect_clean(), 1);
        let (targets, scan) = count_sqlite_steps(
            &mut store,
            async |s| s.store.connection_mut().await,
            async |s| s.scan_board_notice_targets().await,
        )
        .await
        .unwrap();
        let targets = targets.unwrap().expect_clean();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].message_id, key(20_001));
        let (loaded, lookup) = count_sqlite_steps(
            &mut store,
            async |s| s.store.connection_mut().await,
            async |s| s.load_board_notice_handoffs_by_ids(&[key(20_001)]).await,
        )
        .await
        .unwrap();
        assert_eq!(loaded.unwrap().expect_clean()[0].message_id, key(20_001));
        eprintln!("expired={count} expiry={expiry} scan={scan} lookup={lookup}");
        counts.push([expiry, scan, lookup]);
    }
    assert!(counts[0].iter().all(|steps| *steps > 0));
    assert_eq!(counts[0], counts[1]);
}
