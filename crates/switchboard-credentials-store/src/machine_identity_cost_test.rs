use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
#[tokio::test]
async fn singleton_identity_ignores_credential_history() {
    let mut costs = Vec::new();
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store = CredentialsStore::open(&root.path().join(crate::CREDENTIALS_DATABASE))
            .await
            .unwrap();
        let expected = store.load_or_create_machine_id(1).await.unwrap();
        let seeded = sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
            INSERT INTO session_credentials(central_session_id,machine_id,organization_id,enrollment_id,workspace_id,agent_program,endpoint_service_id,endpoint_id,agent_session_id,secret_sealed,created_at,updated_at)
            SELECT printf('019abcde-f001-7a23-8b44-%012x',n),?,'019abcde-f001-7a23-8b45-6789abcdef22','019abcde-f001-7a23-8b45-6789abcdef23',
 '019abcde-f001-7a23-8b45-6789abcdef24','claude','service','claude-local','chat-'||n,x'01',1,2 FROM ids")
            .bind(size)
            .bind(expected.as_str())
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(size).unwrap());
        let plan = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {READ_IDENTITY}"
        )))
        .fetch_all(store.connection_mut().await.unwrap())
        .await
        .unwrap();
        eprintln!("identity {plan:?}");
        assert_eq!(plan.len(), 1);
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
        let read = store.load_or_create_machine_id(2).await.unwrap();
        store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        let work = steps.load(Ordering::Relaxed);
        assert_eq!(read, expected);
        eprintln!("identity {size} steps={work}");
        assert!(work > 0);
        costs.push(work);
    }
    assert!(costs[1] < 2 * costs[0]);
}
