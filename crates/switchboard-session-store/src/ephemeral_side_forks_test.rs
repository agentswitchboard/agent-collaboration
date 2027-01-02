//! Measure real transactions and endpoint isolation with unrelated persisted sessions.
use crate::{ProviderOperationStore, ProviderOperationStoreError, SharedSessionStore};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store_contracts::{ProviderSessionRecord, SessionStore};
use tokio::sync::Mutex;

const SERVICE: &str = "019f0000-0000-7000-8000-000000000001";
const FIRST: &str = "019f0000-0000-7000-8000-000000000002";
const SECOND: &str = "019f0000-0000-7000-8000-000000000003";

fn target() -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": SERVICE, "endpointId": "claude-local"},
        "sessionId": "target",
    }))
    .unwrap()
}

async fn seed_history(store: &mut ProviderOperationStore, size: i64, target: &SessionRef) {
    let owner = ProviderIdentity::try_human("fixture".into()).unwrap();
    store
        .record_session(&ProviderSessionRecord {
            target: target.clone(),
            desired_state: Default::default(),
            antigravity_account_id: None,
            working_directory: "/fixture".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone(),
            approver: owner,
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .unwrap();
    for statement in [
        "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
         INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,
            working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms)
         SELECT target_service_id,'codex-local','other-'||n,working_directory,requested_policy_json,
            created_by_json,approver_json,updated_at_ms
         FROM ids CROSS JOIN provider_session_records WHERE target_session_id='target'",
        "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
         INSERT INTO ephemeral_side_forks(fork_id,service_id,endpoint_id,harness_session_id,created_at,updated_at)
         SELECT printf('019f0000-0000-7000-8000-%012x',1000+n),
            '019f0000-0000-7000-8000-000000000001','codex-local','other-'||n,n,n FROM ids",
    ] {
        let seeded = sqlx::query(statement).bind(size).execute(store.connection_mut().await.unwrap()).await.unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(size).unwrap());
    }
}

fn assert_search(rows: &[sqlx::sqlite::SqliteRow], expected: &str) {
    let plan: Vec<_> = rows
        .iter()
        .map(|row| row.get::<&str, _>("detail"))
        .collect();
    eprintln!("{plan:?}");
    assert!(
        plan.iter()
            .any(|line| line.starts_with("SEARCH ") && line.contains(expected)),
        "{plan:?}"
    );
    assert!(
        plan.iter()
            .all(|line| !line.starts_with("SCAN ") && !line.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

async fn check_plans(store: &mut ProviderOperationStore) {
    let db = store.connection_mut().await.unwrap();
    let explain = |sql: &str| sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    let warm = explain(include_str!("queries/record_last_real_turn_ended_at.sql"))
        .bind(42_i64)
        .bind(SERVICE)
        .bind("claude-local")
        .bind("target")
        .fetch_all(&mut *db)
        .await
        .unwrap();
    assert_search(
        &warm,
        "target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
    );
    for (sql, input) in [
        (
            include_str!("queries/record_last_warm_input_id.sql"),
            Some(FIRST),
        ),
        (
            "SELECT last_warm_input_id FROM provider_session_records
             WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?",
            None,
        ),
    ] {
        let mut query = explain(sql);
        if let Some(input) = input {
            query = query.bind(input);
        }
        let rows = query
            .bind(SERVICE)
            .bind("claude-local")
            .bind("target")
            .fetch_all(&mut *db)
            .await
            .unwrap();
        assert_search(
            &rows,
            "target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
        );
    }
    let record_restart = explain(include_str!("queries/record_pending_restart_turn.sql"))
        .bind(FIRST)
        .bind(SECOND)
        .bind(42_i64)
        .bind(SERVICE)
        .bind("claude-local")
        .bind("target")
        .fetch_all(&mut *db)
        .await
        .unwrap();
    assert_search(
        &record_restart,
        "target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
    );
    for sql in [
        include_str!("queries/pending_restart_turns.sql"),
        include_str!("queries/clear_pending_restart_turns.sql"),
    ] {
        let plan = explain(sql).fetch_all(&mut *db).await.unwrap();
        assert_search(&plan, "provider_session_records_pending_restart");
    }
    let pending = explain(include_str!("queries/pending_ephemeral_forks.sql"))
        .bind(SERVICE)
        .bind("claude-local")
        .fetch_all(&mut *db)
        .await
        .unwrap();
    assert_search(&pending, "ephemeral_side_forks_by_endpoint");
    let clear = explain(include_str!("queries/clear_ephemeral_fork.sql"))
        .bind(SERVICE)
        .bind("claude-local")
        .bind("first")
        .fetch_all(&mut *db)
        .await
        .unwrap();
    assert_search(
        &clear,
        "service_id=? AND endpoint_id=? AND harness_session_id=?",
    );

    // SQLite's VALUES upsert can have an empty query plan. Check the actual
    // three-column uniqueness probe in the VM program, independently of the PK.
    let record = include_str!("queries/record_ephemeral_fork.sql");
    for prefix in ["EXPLAIN QUERY PLAN", "EXPLAIN"] {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{prefix} {record}")))
            .bind(FIRST)
            .bind(SERVICE)
            .bind("claude-local")
            .bind("first")
            .bind(1_i64)
            .bind(1_i64)
            .fetch_all(&mut *db)
            .await
            .unwrap();
        if prefix == "EXPLAIN" {
            assert!(
                rows.iter()
                    .any(|row| row.get::<&str, _>("opcode") == "NoConflict"
                        && row.get::<&str, _>("p4") == "3")
            );
        } else {
            let plan: Vec<_> = rows
                .iter()
                .map(|row| row.get::<&str, _>("detail"))
                .collect();
            eprintln!("upsert: {plan:?}");
            assert!(plan.iter().all(|line| !line.starts_with("SCAN ")));
        }
    }
}

async fn measure(size: i64) -> [usize; 15] {
    let folder = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&folder.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let target = target();
    seed_history(&mut store, size, &target).await;
    check_plans(&mut store).await;
    let endpoint = &target.endpoint;
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let measured = || steps.swap(0, Ordering::Relaxed);
    store
        .record_last_real_turn_ended_at(&target, 42)
        .await
        .unwrap();
    let warm = measured();
    assert_eq!(
        store.last_real_turn_ended_at(&target).await.unwrap(),
        Some(42)
    );
    let read = measured();
    store
        .record_last_warm_input_id(&target, FIRST)
        .await
        .unwrap();
    let write_input = measured();
    assert_eq!(
        store.last_warm_input_id(&target).await.unwrap().as_deref(),
        Some(FIRST)
    );
    let read_input = measured();
    let mut missing = target.clone();
    missing.session_id = "absent".to_owned().try_into().unwrap();
    assert!(matches!(
        store.record_last_warm_input_id(&missing, SECOND).await,
        Err(ProviderOperationStoreError::NotFound)
    ));
    let write_miss = measured();
    assert_eq!(store.last_warm_input_id(&missing).await.unwrap(), None);
    let read_miss = measured();
    store
        .record_pending_restart_turn(&target, FIRST, Some(SECOND), 42)
        .await
        .unwrap();
    let record_restart = measured();
    store
        .record_pending_restart_turn(&missing, SECOND, None, 43)
        .await
        .unwrap();
    let record_restart_miss = measured();
    assert_eq!(
        store.take_pending_restart_turns().await.unwrap(),
        [crate::PendingRestartTurn {
            target: target.clone(),
            turn_id: FIRST.to_owned(),
            agent_turn_id: Some(SECOND.to_owned()),
            recorded_at_ms: 42
        }]
    );
    let take_restart = measured();
    assert!(store.take_pending_restart_turns().await.unwrap().is_empty());
    let take_restart_empty = measured();
    for (turn, time) in [("", 0), ("part\0tail", 0), (FIRST, -1)] {
        assert!(matches!(
            store
                .record_pending_restart_turn(&target, turn, None, time)
                .await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
    }
    for invalid in ["", "part\0tail"] {
        assert!(matches!(
            store.record_last_warm_input_id(&target, invalid).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
    }
    measured();
    store
        .record_ephemeral_fork(endpoint, "first", FIRST, 10)
        .await
        .unwrap();
    let insert = measured();
    store
        .record_ephemeral_fork(endpoint, "second", SECOND, 11)
        .await
        .unwrap();
    measured();
    store
        .record_ephemeral_fork(
            endpoint,
            "first",
            "019f0000-0000-7000-8000-000000000004",
            12,
        )
        .await
        .unwrap();
    let upsert = measured();
    let pending = store.pending_ephemeral_forks(endpoint).await.unwrap();
    let list = measured();
    assert_eq!(pending, ["first", "second"]);
    let saved: (String, i64, i64) = sqlx::query_as(
        "SELECT fork_id, created_at, updated_at FROM ephemeral_side_forks
         WHERE service_id=? AND endpoint_id=? AND harness_session_id=?",
    )
    .bind(SERVICE)
    .bind("claude-local")
    .bind("first")
    .fetch_one(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(saved, (FIRST.to_owned(), 10, 12));
    measured();
    store.clear_ephemeral_fork(endpoint, "first").await.unwrap();
    let clear = measured();
    store.clear_ephemeral_fork(endpoint, "first").await.unwrap();
    let miss = measured();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    assert_eq!(
        store.pending_ephemeral_forks(endpoint).await.unwrap(),
        ["second"]
    );
    store.close().await.unwrap();
    [
        warm,
        read,
        write_input,
        read_input,
        write_miss,
        read_miss,
        record_restart,
        record_restart_miss,
        take_restart,
        take_restart_empty,
        insert,
        upsert,
        list,
        clear,
        miss,
    ]
}

#[tokio::test]
async fn turn_history_and_fork_cleanup_seek_only_the_requested_endpoint() {
    let small = measure(100).await;
    let large = measure(5000).await;
    for ((name, before), after) in [
        "record end",
        "read end",
        "record warm input",
        "read warm input",
        "record warm input miss",
        "read warm input miss",
        "record restart",
        "record restart miss",
        "take restart (select and clear)",
        "take restart empty (select and clear)",
        "insert",
        "upsert",
        "list",
        "clear",
        "clear miss",
    ]
    .into_iter()
    .zip(small)
    .zip(large)
    {
        eprintln!("{name} VM steps 100={before}, 5000={after}");
        if name.contains("warm input") || name.contains("restart") {
            assert_eq!(before, after, "{name} must scale at 1.00×");
        }
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "{name}: {before} -> {after}"
        );
    }
}

#[tokio::test]
async fn taking_pending_restart_turns_skips_and_clears_a_damaged_row() {
    let folder = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&folder.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let target = target();
    seed_history(&mut store, 1, &target).await;
    store
        .record_pending_restart_turn(&target, FIRST, Some(SECOND), 42)
        .await
        .unwrap();
    let damaged = sqlx::query(
        "UPDATE provider_session_records SET pending_restart_turn_id = '',
         pending_restart_recorded_at_ms = 43 WHERE target_session_id = 'other-1'",
    )
    .execute(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(damaged.rows_affected(), 1);

    let pending = store.take_pending_restart_turns().await.unwrap();

    assert_eq!(
        pending,
        [crate::PendingRestartTurn {
            target,
            turn_id: FIRST.to_owned(),
            agent_turn_id: Some(SECOND.to_owned()),
            recorded_at_ms: 42,
        }]
    );
    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_session_records WHERE pending_restart_turn_id IS NOT NULL",
    )
    .fetch_one(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(remaining, 0);
    assert!(store.take_pending_restart_turns().await.unwrap().is_empty());
    store.close().await.unwrap();
}

#[tokio::test]
async fn locked_store_keeps_equal_harness_ids_separate_and_rejects_invalid_fork_ids() {
    let folder = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&folder.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let endpoint = target().endpoint;
    assert!(matches!(
        store
            .record_ephemeral_fork(&endpoint, "same", "bad", 1)
            .await,
        Err(ProviderOperationStoreError::InvalidIdentity)
    ));
    let mut other = endpoint.clone();
    other.endpoint_id = "codex-local".to_owned().try_into().unwrap();
    let shared = SharedSessionStore::new(Arc::new(Mutex::new(store)));
    let mut guard = shared.lock().await;
    guard
        .record_ephemeral_fork(&endpoint, "same", FIRST, 1)
        .await
        .unwrap();
    guard
        .record_ephemeral_fork(&other, "same", SECOND, 2)
        .await
        .unwrap();
    guard.clear_ephemeral_fork(&endpoint, "same").await.unwrap();
    assert!(
        guard
            .pending_ephemeral_forks(&endpoint)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        guard.pending_ephemeral_forks(&other).await.unwrap(),
        ["same"]
    );
}

#[tokio::test]
async fn reservation_survives_restart_and_stale_writes_cannot_reset_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sessions.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let target = target();
    seed_history(&mut store, 1, &target).await;
    store
        .record_last_real_turn_ended_at(&target, 42)
        .await
        .unwrap();
    let reservation = store
        .reserve_warm_ping(&target, FIRST, 120_042, 0)
        .await
        .unwrap();
    store.close().await.unwrap();

    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let progress = store.warm_progress(&target).await.unwrap().unwrap();
    assert_eq!(
        progress,
        crate::WarmProgress {
            last_real_end_ms: 42,
            last_turn_end_ms: 120_042,
            pings_sent: 1,
            stopped: None,
        }
    );
    assert_eq!(
        store.last_warm_input_id(&target).await.unwrap().as_deref(),
        Some(FIRST)
    );
    assert!(
        store
            .reserve_warm_ping(&target, SECOND, 120_043, 0)
            .await
            .is_err()
    );
    assert!(
        store
            .record_last_real_turn_ended_at(&target, 42)
            .await
            .is_err()
    );
    assert_eq!(store.warm_progress(&target).await.unwrap(), Some(progress));

    store
        .record_last_real_turn_ended_at(&target, 121_000)
        .await
        .unwrap();
    store
        .reserve_warm_ping(&target, SECOND, 241_000, 0)
        .await
        .unwrap();
    assert!(!store.refund_warm_ping(reservation).await.unwrap());
    assert!(
        !store
            .finish_warm_ping(&target, FIRST, progress)
            .await
            .unwrap()
    );
    let current = store.warm_progress(&target).await.unwrap().unwrap();
    assert_eq!(current.last_real_end_ms, 121_000);
    assert_eq!(current.last_turn_end_ms, 241_000);
    assert_eq!(current.pings_sent, 1);
}

async fn measure_warm_progress(size: i64) -> [usize; 4] {
    let folder = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&folder.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let target = target();
    seed_history(&mut store, size, &target).await;
    store
        .record_last_real_turn_ended_at(&target, 42)
        .await
        .unwrap();
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    let db = store.connection_mut().await.unwrap();
    for (statement, count) in [
        (include_str!("queries/read_warm_progress.sql"), 3),
        (include_str!("queries/reserve_warm_ping.sql"), 8),
        (include_str!("queries/refund_warm_ping.sql"), 9),
        (include_str!("queries/finish_warm_ping.sql"), 8),
    ] {
        let mut query = sqlx::query(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {statement}"
        )))
        .bind(SERVICE)
        .bind("claude-local")
        .bind("target");
        for _ in 3..count {
            query = query.bind(1_i64);
        }
        let rows = query.fetch_all(&mut *db).await.unwrap();
        assert_search(
            &rows,
            "target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
        );
    }
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let measured = || steps.swap(0, Ordering::Relaxed);
    let before = store.warm_progress(&target).await.unwrap().unwrap();
    let read = measured();
    let reservation = store
        .reserve_warm_ping(&target, FIRST, 60_042, 0)
        .await
        .unwrap();
    let reserve = measured();
    assert!(store.refund_warm_ping(reservation).await.unwrap());
    let refund = measured();
    assert_eq!(store.warm_progress(&target).await.unwrap(), Some(before));
    store
        .reserve_warm_ping(&target, SECOND, 60_052, 0)
        .await
        .unwrap();
    measured();
    let missed = crate::WarmProgress {
        last_turn_end_ms: 61_000,
        pings_sent: 1,
        stopped: Some(crate::WarmStop::CacheMissed),
        ..before
    };
    assert!(
        store
            .finish_warm_ping(&target, SECOND, missed)
            .await
            .unwrap()
    );
    let finish = measured();
    assert_eq!(store.warm_progress(&target).await.unwrap(), Some(missed));
    assert!(
        store
            .reserve_warm_ping(&target, FIRST, 121_000, 1)
            .await
            .is_err()
    );
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    store.close().await.unwrap();
    [read, reserve, refund, finish]
}

#[tokio::test]
async fn warm_progress_queries_seek_the_session() {
    let small = measure_warm_progress(100).await;
    let large = measure_warm_progress(5000).await;
    for ((name, before), after) in ["read", "reserve", "refund", "finish"]
        .into_iter()
        .zip(small)
        .zip(large)
    {
        eprintln!("{name} VM steps 100={before}, 5000={after}");
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "{name}: {before} -> {after}"
        );
    }
}
