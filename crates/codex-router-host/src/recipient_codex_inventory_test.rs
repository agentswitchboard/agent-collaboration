use super::{CodexSessionInventory, SessionId, SessionInventory, SessionInventoryAnswer};
use collaboration_runtime::{NativeGenerationGate, UnmaterializedThreadHolder};
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::sync::Arc;

#[tokio::test]
async fn large_catalog_lookup_needs_only_the_active_thread_key() {
    let home = tempfile::tempdir().unwrap();
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    // Omit the page index and listing columns so a return to pagination cannot pass.
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, first_user_message TEXT);
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < 20000)
         INSERT INTO threads SELECT printf('019f0000-0000-7000-8000-%012d', n),
             n = 2, printf('%03072d', n) FROM ids;",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    let inventory = CodexSessionInventory::new(
        home.path().to_owned(),
        Arc::new(UnmaterializedThreadHolder::new()),
        NativeGenerationGate::default(),
    );
    for (number, expected) in [
        (1, SessionInventoryAnswer::Complete(1)),
        (2, SessionInventoryAnswer::AtLeast(0)),
        (20001, SessionInventoryAnswer::AtLeast(0)),
    ] {
        let id: SessionId = format!("019f0000-0000-7000-8000-{number:012}")
            .parse()
            .unwrap();
        assert_eq!(inventory.lookup_session(&id).await, expected, "{number}");
        let plan = sqlx::query(
            "EXPLAIN QUERY PLAN SELECT 1 FROM threads WHERE id = ? AND archived = 0 LIMIT 1",
        )
        .bind(id.as_str())
        .fetch_all(&mut connection)
        .await
        .unwrap();
        let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
        assert!(
            details.iter().any(|line| line
                .contains("SEARCH threads USING INDEX sqlite_autoindex_threads_1 (id=?)")),
            "{details:?}"
        );
        assert!(
            !details.iter().any(|line| line.contains("SCAN threads")),
            "{details:?}"
        );
    }
    connection.close().await.unwrap();
}
