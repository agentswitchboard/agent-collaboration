#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use crate::store_test::profile;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_account_contracts::{
    AccountProfileStorePort, ObservationId, QuotaRunRateObservation,
};

#[tokio::test]
async fn bounded_prune_cost_does_not_grow_with_expired_history() {
    let mut costs = Vec::new();
    for count in [100, 5000] {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .unwrap();
        let steps = Arc::new(AtomicUsize::new(0));
        {
            let mut db = store.connection.lock().await;
            sqlx::query("INSERT INTO account_profiles (id,harness,label,auth_method,owner_person_id,admin_status,created_at,updated_at)
            VALUES ('019abcde-f001-7a23-8b45-6789abcdef21','codex','fixture','oauth','019abcde-f001-7a23-8b45-6789abcdef22','enabled',1,1)").execute(&mut *db).await.unwrap();
            sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO quota_run_rate_observations(id,profile_id,window_minutes,reset_at_ms,remaining_bps,observed_at_ms,created_at,updated_at)
            SELECT printf('019abcde-f002-7a23-8b45-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef21',300,9000,9000,i,i,i FROM ids")
                .bind(count).execute(&mut *db).await.unwrap();
            let counter = steps.clone();
            db.lock_handle()
                .await
                .unwrap()
                .set_progress_handler(1, move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    true
                });
        }
        assert_eq!(
            store.prune_run_rate_observations(6000, 10).await.unwrap(),
            10
        );
        let mut db = store.connection.lock().await;
        db.lock_handle().await.unwrap().remove_progress_handler();
        let work = steps.load(Ordering::Relaxed);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT min(observed_at_ms) FROM quota_run_rate_observations"
            )
            .fetch_one(&mut *db)
            .await
            .unwrap(),
            11
        );
        eprintln!("rows={count} prune limit=10 VM steps={work}");
        costs.push(work);
    }
    assert!(costs[0] > 0 && costs[1] > 0 && costs[1] < 2 * costs[0]);
}

const DAY: i64 = 86_400_000;

async fn seed_history(store: &AccountStore, count: i64) {
    let row = profile(1);
    store.save_profile(&row).await.unwrap();
    sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
        INSERT INTO quota_run_rate_observations(id,profile_id,window_minutes,reset_at_ms,remaining_bps,observed_at_ms,created_at,updated_at)
        SELECT printf('019abcde-f002-7a23-8b45-%012x',i),?,300,30000,9000,i,i,i FROM ids")
        .bind(count).bind(String::from(row.profile_id)).execute(&mut *store.connection.lock().await).await.unwrap();
}

async fn record(store: &AccountStore, at: i64, now: i64) {
    store
        .record_run_rate_observation(
            ObservationId::new_v7(at.unsigned_abs(), [1; 10]),
            profile(1).profile_id,
            QuotaRunRateObservation {
                observed_at_ms: at,
                window_minutes: 300,
                reset_at_ms: at + 1000,
                remaining_bps: 8000,
            },
            now,
        )
        .await
        .unwrap();
}

async fn times(store: &AccountStore) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT observed_at_ms FROM quota_run_rate_observations ORDER BY observed_at_ms",
    )
    .fetch_all(&store.readers)
    .await
    .unwrap()
}

#[tokio::test]
async fn first_insert_each_utc_day_prunes_in_short_commits_and_keeps_eight_days() {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    seed_history(&store, 20_000).await;
    let now = 9 * DAY;
    for day in 1..=8 {
        let at = day * DAY;
        sqlx::query("INSERT INTO quota_run_rate_observations(id,profile_id,window_minutes,reset_at_ms,remaining_bps,observed_at_ms,created_at,updated_at)
             VALUES(?,?,10080,?,8000,?,?,?)")
             .bind(String::from(ObservationId::new_v7(at.unsigned_abs(),[2;10])))
             .bind(String::from(profile(1).profile_id)).bind(at+DAY).bind(at).bind(at).bind(at)
             .execute(&mut *store.connection.lock().await).await.unwrap();
    }
    let batches = Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let mut db = store.connection.lock().await;
        let mut handle = db.lock_handle().await.unwrap();
        let deleted = Arc::new(AtomicUsize::new(0));
        let updates = deleted.clone();
        handle.set_update_hook(move |row| {
            if matches!(row.operation, sqlx::sqlite::SqliteOperation::Delete) {
                updates.fetch_add(1, Ordering::Relaxed);
            }
        });
        let committed = batches.clone();
        handle.set_commit_hook(move || {
            let n = deleted.swap(0, Ordering::Relaxed);
            if n != 0 {
                committed.lock().unwrap().push(n);
            }
            true
        });
    }
    record(&store, now, now).await;
    assert_eq!(batches.lock().unwrap().as_slice(), [500; 40]);
    assert_eq!(
        times(&store).await,
        (1..=9).map(|d| d * DAY).collect::<Vec<_>>()
    );
    // Late arrival would already qualify for deletion if the claim were lost.
    record(&store, 1, now + DAY - 1).await;
    assert_eq!(times(&store).await[0], 1);
    assert_eq!(batches.lock().unwrap().len(), 40);
    record(&store, now + DAY, now + DAY).await;
    assert_eq!(
        times(&store).await,
        (2..=10).map(|d| d * DAY).collect::<Vec<_>>()
    );
    assert_eq!(batches.lock().unwrap().last(), Some(&2));
}

#[tokio::test]
async fn a_failed_prune_cannot_undo_the_insert_and_retries_only_on_the_next_day() {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    seed_history(&store, 1).await;
    let commits = Arc::new(AtomicUsize::new(0));
    let attempts = commits.clone();
    // Allow the measurement to commit, veto only the following DELETE.
    store
        .connection
        .lock()
        .await
        .lock_handle()
        .await
        .unwrap()
        .set_commit_hook(move || attempts.fetch_add(1, Ordering::Relaxed) != 1);
    let now = 9 * DAY;
    record(&store, now, now).await;
    assert_eq!(commits.load(Ordering::Relaxed), 2);
    assert_eq!(times(&store).await, [1, now]);
    record(&store, now + 1, now + 1).await;
    assert_eq!(times(&store).await, [1, now, now + 1]);
    record(&store, now + DAY, now + DAY).await;
    assert_eq!(times(&store).await, [now, now + 1, now + DAY]);
}

#[tokio::test]
async fn a_longer_window_extends_retention_for_later_short_measurements() {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    seed_history(&store, 1).await;
    let now = 9 * DAY;
    store
        .record_run_rate_observation(
            ObservationId::new_v7(now.unsigned_abs(), [3; 10]),
            profile(1).profile_id,
            QuotaRunRateObservation {
                observed_at_ms: now,
                window_minutes: 9 * 24 * 60,
                reset_at_ms: now + DAY,
                remaining_bps: 8500,
            },
            now,
        )
        .await
        .unwrap();
    assert_eq!(times(&store).await, [1, now]);
    record(&store, now + DAY, now + DAY).await;
    assert_eq!(times(&store).await, [1, now, now + DAY]);
    record(&store, now + 2 * DAY, now + 2 * DAY).await;
    assert_eq!(times(&store).await, [now, now + DAY, now + 2 * DAY]);
}
