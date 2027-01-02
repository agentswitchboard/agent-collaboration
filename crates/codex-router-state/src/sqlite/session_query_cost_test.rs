use super::{
    AsyncSqliteStateStore, BUCKET, CUTOFF, END, OLD_COMPACTION, OLD_ENDED, OLD_OPEN, START,
    acquire, history_store, release,
};
use crate::sqlite::session_rollups::{ENDED_SESSION_INTERVALS, OPEN_SESSION_INTERVALS};
use sqlx::Row;

async fn vm_steps<T, E: std::fmt::Debug>(
    store: &AsyncSqliteStateStore,
    call: impl Future<Output = Result<T, E>>,
) -> (usize, T) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let steps = Arc::new(AtomicUsize::new(0));
    let meter = Arc::clone(&steps);
    // The store has one connection. Return it to the pool before the operation.
    store
        .pool
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            meter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let outcome = call.await;
    store
        .pool
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    let count = steps.load(Ordering::Relaxed);
    assert!(count > 0);
    (count, outcome.unwrap())
}

#[tokio::test]
async fn manual_pin_cost_is_independent_of_unrelated_sessions() {
    use crate::account::{AccountRecord, AccountStatus};
    use codex_router_core::{ids::AccountId, provider::Provider};
    let mut first = None;
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let store = AsyncSqliteStateStore::open(&root.path().join("provider-proxy.sqlite"))
            .await
            .unwrap();
        let account = AccountId::new("target").unwrap();
        store
            .upsert_account(
                &AccountRecord::new(
                    Provider::Openai,
                    account.clone(),
                    "target",
                    AccountStatus::Enabled,
                )
                .with_active_credential_generation(1),
            )
            .await
            .unwrap();
        sqlx::query("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?)
            INSERT INTO session_account_affinities(provider,session_id,account_id,last_seen_unix_seconds,pin_version)
            SELECT 'openai','session-'||i,'target',100,0 FROM n").bind(size).execute(&store.pool).await.unwrap();
        let session = format!("session-{size}");
        let (pick, selected) = vm_steps(
            &store,
            store.force_rebind_session_account_affinity(Provider::Openai, &session, &account, 150),
        )
        .await;
        let (hit, loaded) = vm_steps(
            &store,
            store.load_session_account_affinity(Provider::Openai, &session),
        )
        .await;
        let (miss, missing) = vm_steps(
            &store,
            store.load_session_account_affinity(Provider::Openai, "missing"),
        )
        .await;
        assert_eq!(loaded, selected);
        assert_eq!(loaded.unwrap().pin_version(), 1);
        assert!(missing.is_none());
        let counts = [pick, hit, miss];
        eprintln!("manual_pin_cost rows={size} [rebind,hit,miss]={counts:?}");
        let baseline = first.get_or_insert(counts);
        for (work, base) in counts.iter().zip(baseline.iter()) {
            assert!(*work > 0 && *work < 2 * base);
        }
    }
}

async fn seed_history(finished: u64) -> AsyncSqliteStateStore {
    let store = history_store().await;
    for index in 0..finished {
        let key = format!("finished-{index}");
        let at = CUTOFF + 2 * index;
        acquire(&store, "responses", "p", &key, "first", at).await;
        release(&store, "responses", "p", &key, at + 1).await;
    }
    acquire(&store, "responses", "p", "expired", "first", CUTOFF - 2).await;
    release(&store, "responses", "p", "expired", CUTOFF - 1).await;
    acquire(&store, "responses", "p", "recent", "first", START).await;
    release(&store, "responses", "p", "recent", START + 1).await;
    acquire(&store, "responses", "p", "open", "first", START).await;
    store
}

struct ReferenceSteps {
    ended: usize,
    open: usize,
    compaction: usize,
}

async fn measure_reference(store: &AsyncSqliteStateStore) -> ReferenceSteps {
    let end = i64::try_from(START + BUCKET).unwrap();
    let (ended, terminal_rows) = vm_steps(
        store,
        sqlx::query(OLD_ENDED)
            .bind("responses")
            .bind(end)
            .bind(i64::try_from(START).unwrap())
            .fetch_all(&store.pool),
    )
    .await;
    assert_eq!(terminal_rows.len(), 1);
    let (open, open_rows) = vm_steps(
        store,
        sqlx::query(OLD_OPEN)
            .bind("responses")
            .bind(end)
            .fetch_all(&store.pool),
    )
    .await;
    assert_eq!(open_rows.len(), 1);

    // Acquire inside the meter and return the only connection before it detaches.
    let (compaction, deleted) = vm_steps(store, async {
        let mut transaction = store.pool.begin().await?;
        let result = sqlx::query(OLD_COMPACTION)
            .bind("responses")
            .bind(i64::try_from(CUTOFF).unwrap())
            .execute(&mut *transaction)
            .await?;
        transaction.rollback().await?;
        Ok::<_, sqlx::Error>(result.rows_affected())
    })
    .await;
    assert_eq!(deleted, 2, "only the expired start and end");
    ReferenceSteps {
        ended,
        open,
        compaction,
    }
}

async fn measure_history(store: &AsyncSqliteStateStore, finished: u64) -> (usize, usize) {
    let (refresh, ()) = vm_steps(
        store,
        store.refresh_active_session_rollups_for_interval(
            "responses",
            START,
            START + BUCKET,
            BUCKET,
        ),
    )
    .await;
    let (compact, ()) = vm_steps(
        store,
        store.compact_completed_active_session_events_before("responses", CUTOFF),
    )
    .await;
    eprintln!("finished={finished} refresh={refresh} compact={compact}");
    let rollups = store
        .active_session_rollups_for_route_band("responses", START, START + BUCKET)
        .await
        .unwrap();
    assert_eq!(rollups.len(), 1);
    assert_eq!(rollups[0].active_session_seconds(), BUCKET + 1);
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM active_session_events")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(remaining, i64::try_from(2 * finished + 3).unwrap());
    (refresh, compact)
}

#[tokio::test]
async fn refresh_and_compaction_steps_stay_flat_with_retained_history() {
    let small_store = seed_history(100).await;
    let medium_store = seed_history(5_000).await;
    let before = measure_reference(&small_store).await;
    let after = measure_reference(&medium_store).await;
    for (query, small, large) in [
        ("OLD_ENDED", before.ended, after.ended),
        ("OLD_OPEN", before.open, after.open),
        ("OLD_COMPACTION", before.compaction, after.compaction),
    ] {
        eprintln!("{query} steps at 100={small}, at 5000={large}");
        assert!(
            large >= 10 * small,
            "{query} expected at least 10x growth, got {small} to {large}"
        );
    }

    let baseline = measure_history(&small_store, 100).await;
    let large_store = seed_history(20_000).await;
    for (size, store) in [(5_000, &medium_store), (20_000, &large_store)] {
        let measured = measure_history(store, size).await;
        for (operation, small, large) in [
            ("refresh", baseline.0, measured.0),
            ("compaction", baseline.1, measured.1),
        ] {
            // Allow a few extra VM instructions for index seeks, never one per session.
            assert!(
                large <= small + 100 && large < 2 * small,
                "{operation} grew from {small} steps at 100 sessions to {large} at {size}"
            );
        }
    }
}

async fn explain(store: &AsyncSqliteStateStore, statement: &'static str, bounds: &[u64]) -> String {
    let sql = sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {statement}"));
    let mut query = sqlx::query(sql).bind("responses");
    for bound in bounds {
        query = query.bind(i64::try_from(*bound).unwrap());
    }
    let plan = query
        .fetch_all(&store.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>()
        .join("\n");
    eprintln!("{statement}\n{plan}");
    assert!(!plan.is_empty());
    plan
}

#[tokio::test]
async fn refresh_seeks_by_account_reservation_and_legacy_start_range() {
    let store = history_store().await;
    explain(&store, OLD_ENDED, &[END, START]).await;
    explain(&store, OLD_OPEN, &[END]).await;
    explain(&store, OLD_COMPACTION, &[CUTOFF]).await;

    let ended = explain(&store, ENDED_SESSION_INTERVALS, &[END, START]).await;
    let open = explain(&store, OPEN_SESSION_INTERVALS, &[END, CUTOFF]).await;
    assert!(ended.contains("active_session_events_route_lookup (route_band=? AND account_id=? AND event_unix_seconds>?)"), "{ended}");
    assert!(open.contains("active_session_events_reservation_terminal_lookup (route_band=? AND process_run_id=? AND reservation_id=? AND event_kind=?)"), "{open}");
    assert!(open.contains("active_session_events_terminal_interval_lookup (route_band=? AND event_kind=? AND session_started_unix_seconds<?)"), "{open}");
    for plan in [ended, open] {
        for line in plan.lines() {
            if let Some(scan) = line.strip_prefix("SCAN ") {
                assert!(
                    !matches!(
                        scan.split_whitespace().next(),
                        Some("active_session_events" | "acquired" | "terminal")
                    ),
                    "{plan}"
                );
            }
            if line.starts_with("SEARCH terminal ") {
                assert!(
                    line.contains("route_band=? AND process_run_id=? AND reservation_id=?"),
                    "{line}"
                );
            }
        }
    }
}
