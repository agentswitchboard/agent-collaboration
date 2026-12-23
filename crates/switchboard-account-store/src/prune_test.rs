#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_account_contracts::AccountProfileStorePort;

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
            sqlx::query("INSERT INTO account_profiles (id,harness,label,home_kind,credential_class,owner_person_id,admin_status,created_at,updated_at)
            VALUES ('019abcde-f001-7a23-8b45-6789abcdef21','codex','fixture','managed_isolated','personal','019abcde-f001-7a23-8b45-6789abcdef22','enabled',1,1)").execute(&mut *db).await.unwrap();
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
