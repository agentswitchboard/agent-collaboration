use super::*;
use crate::session_log_test_support::{AT_MS, store_with_session};

const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";

/// Stores `last_sequence` for `SENDER` in the session's order index, as a damaged file might.
async fn store_sender_order(store: &mut crate::SessionLogStore, session_log_id: &str, last: i64) {
    sqlx::query(
        "INSERT INTO session_sender_order (sender_order_row_id, session_log_id, sender_person_id, \
         last_sequence, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(store.ids().mint_text(AT_MS))
    .bind(session_log_id)
    .bind(SENDER)
    .bind(last)
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(store.connection.get().await.expect("writer connection"))
    .await
    .expect("stored order");
}

async fn session_log_id(store: &mut crate::SessionLogStore, key: &crate::SessionLogKey) -> String {
    sqlx::query_scalar("SELECT session_log_id FROM session_headers WHERE session_key = ?")
        .bind(key.as_str())
        .fetch_one(store.connection.get().await.expect("writer connection"))
        .await
        .expect("session log id")
}

#[tokio::test]
async fn a_sender_with_no_order_row_has_admitted_nothing_yet() {
    let (_folder, mut store, key) = store_with_session("unordered").await;

    let last = store.sender_last_sequence(&key, SENDER).await;

    assert_eq!(last.expect("read"), 0);
}

#[tokio::test]
async fn a_stored_sequence_is_read_back_as_it_was_admitted() {
    let (_folder, mut store, key) = store_with_session("ordered").await;
    let id = session_log_id(&mut store, &key).await;
    store_sender_order(&mut store, &id, 7).await;

    let last = store.sender_last_sequence(&key, SENDER).await;

    assert_eq!(last.expect("read"), 7);
}

#[tokio::test]
async fn a_negative_stored_sequence_is_an_invalid_row_never_an_empty_order() {
    let (_folder, mut store, key) = store_with_session("damaged").await;
    let id = session_log_id(&mut store, &key).await;
    store_sender_order(&mut store, &id, -5).await;

    let last = store.sender_last_sequence(&key, SENDER).await;

    assert!(
        matches!(last, Err(SessionLogStoreError::InvalidRow("last_sequence"))),
        "{last:?}"
    );
}
