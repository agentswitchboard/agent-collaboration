use crate::{
    SessionLogEventPayload, SessionLogGroupMember, SessionLogTrouble,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
};
use sqlx::{Connection, SqliteConnection};

/// UW-22 removal probe. If SQLx learns about SQLite's automatic rollback,
/// this pin should fail and the store's reconnect can be reconsidered.
#[tokio::test]
async fn sqlx_depth_survives_sqlite_automatic_rollback_on_full() {
    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE sample (payload BLOB)")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("PRAGMA max_page_count = 2")
        .execute(&mut connection)
        .await
        .unwrap();
    let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let error = sqlx::query("INSERT INTO sample VALUES (zeroblob(131072))")
        .execute(&mut *transaction)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("13")
    );
    drop(transaction);
    connection.ping().await.unwrap();
    assert!(
        connection.is_in_transaction(),
        "SQLx fixed UW-22, check whether the workaround can be removed"
    );
    assert!(matches!(
        connection.begin_with("BEGIN IMMEDIATE").await,
        Err(sqlx::Error::InvalidSavePointStatement)
    ));
    // SQLite itself has no transaction, so the very same SQL succeeds.
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("ROLLBACK")
        .execute(&mut connection)
        .await
        .unwrap();
}

#[tokio::test]
async fn full_log_keeps_the_same_history_and_durability_across_retries() {
    let (_root, mut store, key) = store_with_session("retry").await;
    let before = store.head(&key).await.unwrap().unwrap();
    let policy = store.durability().await.unwrap();
    let record = event(
        &store,
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("full", 1, &"text ".repeat(24_000)),
        },
    );
    let group = [SessionLogGroupMember::Events {
        session_key: key.clone(),
        events: vec![record.clone()],
    }];
    store.cap_file_pages(1).await.unwrap();
    for _ in 0..2 {
        let failure = store.commit_group(&group, AT_MS).await.unwrap_err();
        assert_eq!(failure.store_error().trouble(), SessionLogTrouble::Full);
        assert_eq!(store.head(&key).await.unwrap().unwrap(), before);
        assert_eq!(store.durability().await.unwrap(), policy);
    }
    store.cap_file_pages(u32::MAX).await.unwrap();
    store.commit_group(&group, AT_MS).await.unwrap();
    let saved = store.events_after(&before.history_id, 0, 2).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].event_id, record.event_id);
    assert_eq!(saved[0].record.payload, record.payload);
}
