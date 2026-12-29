use crate::TokioWorkspaceHost;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, Statement, StatementBatch,
};
use std::sync::Arc;

fn insert(sql: &'static str) -> StatementBatch {
    StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement { sql, args: vec![] },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    }
}

#[tokio::test]
async fn full_disk_object_batch_retries_without_restarting_the_host() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let host = TokioWorkspaceHost::open(root.path(), clock).await.unwrap();
    let workspace = "019f0000-0000-7000-8000-000000000001".parse().unwrap();
    let storage = host.fixture_workspace_storage(&workspace).await.unwrap();
    let pool = storage.opened().await.unwrap().pool();
    sqlx::query("CREATE TABLE full_probe(id INTEGER PRIMARY KEY, payload BLOB)")
        .execute(pool)
        .await
        .unwrap();
    let first = insert("INSERT INTO full_probe VALUES(1,zeroblob(1))");
    assert!(matches!(
        storage.run_batch(first).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    sqlx::query("PRAGMA max_page_count = 1")
        .execute(pool)
        .await
        .unwrap();
    let next = insert("INSERT INTO full_probe VALUES(2,zeroblob(4194304))");
    assert!(storage.run_batch(next.clone()).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT id FROM full_probe")
            .fetch_all(pool)
            .await
            .unwrap(),
        [1]
    );
    sqlx::query("PRAGMA max_page_count = 1073741823")
        .execute(pool)
        .await
        .unwrap();
    assert!(matches!(
        storage.run_batch(next).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT id FROM full_probe ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap(),
        [1, 2]
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(pool)
            .await
            .unwrap(),
        "ok"
    );
    host.close().await;
}
