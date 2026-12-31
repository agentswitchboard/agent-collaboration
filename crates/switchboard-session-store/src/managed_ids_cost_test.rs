use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
#[tokio::test]
async fn managed_id_inventory_is_one_covering_index_walk() {
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store =
            ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
                .await
                .unwrap();
        sqlx::query(r#"WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
            INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms)
            SELECT '019abcde-f001-7a23-8b45-6789abcdef20','claude-local','chat-'||n,'/fixture','{"access":"write-restricted"}','{"humanId":"creator"}','{"humanId":"approver"}',1 FROM ids"#)
            .bind(size)
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let plan = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {MANAGED_IDS}"
        )))
        .fetch_all(store.connection_mut().await.unwrap())
        .await
        .unwrap();
        eprintln!("managed {plan:?}");
        assert!(
            plan.iter()
                .any(|r| r.3.contains("COVERING INDEX provider_session_target_id"))
        );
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
        let ids = store.managed_session_ids().await.unwrap();
        store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        let work = steps.load(Ordering::Relaxed);
        assert_eq!(ids.len(), usize::try_from(size).unwrap());
        assert!(ids.contains("chat-1") && ids.contains(&format!("chat-{size}")));
        eprintln!("managed {size} steps={work}");
        assert!(work > 0 && work < 16 * ids.len());
    }
}
