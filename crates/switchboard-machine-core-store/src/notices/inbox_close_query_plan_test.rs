use super::*;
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
