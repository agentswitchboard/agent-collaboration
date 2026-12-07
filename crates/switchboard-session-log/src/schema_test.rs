use crate::{
    ItemState, SessionLogEventPayload, SessionLogGroupMember, SessionLogMemberOutcome,
    SessionLogStore, SessionLogStoreError,
    session_log_test_support::{AT_MS, assistant_message, event, opened_store, store_with_session},
};

#[tokio::test]
async fn an_empty_store_opens_with_every_table_and_forced_writes() {
    let (_folder, mut store) = opened_store().await;

    let durability = store.durability().await.expect("durability");
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         AND name NOT LIKE '\\_sqlx%' ESCAPE '\\' AND name NOT LIKE 'session_search_index_%' ORDER BY name",
    )
    .fetch_all(&mut store.connection)
    .await
    .expect("tables");

    assert_eq!(durability.journal_mode, "wal");
    assert_eq!(durability.synchronous, 2, "synchronous = FULL");
    assert!(durability.fullfsync, "fullfsync on");
    assert!(durability.checkpoint_fullfsync, "checkpoint_fullfsync on");
    assert_eq!(
        tables,
        [
            "approval_waits",
            "session_drafts",
            "session_events",
            "session_headers",
            "session_histories",
            "session_items",
            "session_search_entries",
            "session_search_index",
            "session_turns",
        ]
    );
}

#[tokio::test]
async fn reopening_keeps_saved_events_and_applies_nothing_again() {
    let (folder, mut store, key) = store_with_session("reopen").await;
    let item = assistant_message("item-1", 1, "kept");
    let opened = event(&store, SessionLogEventPayload::ItemOpened { item });
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![opened],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    drop(store);

    let mut reopened = SessionLogStore::open(&folder.path().join(crate::SESSION_LOG_FILE_NAME))
        .await
        .expect("reopen");
    let head = reopened.head(&key).await.expect("head").expect("session");

    assert_eq!(head.newest_event_number, 1);
}

#[tokio::test]
async fn an_unknown_stored_state_is_refused_on_read_never_coerced() {
    let (_folder, mut store, key) = store_with_session("bad-state").await;
    let item = assistant_message("item-1", 1, "text");
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event(&store, SessionLogEventPayload::ItemOpened { item })],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    assert!(matches!(
        outcomes.as_slice(),
        [SessionLogMemberOutcome::EventsSaved { .. }]
    ));
    sqlx::query("UPDATE session_items SET item_state = 'halfOpen'")
        .execute(&mut store.connection)
        .await
        .expect("corrupt the row");
    let head = store.head(&key).await.expect("head").expect("session");

    let read = store.view(&head.history_id).await;

    assert!(
        matches!(read, Err(SessionLogStoreError::UnknownKind(ref unknown)) if unknown.column == "session_items.item_state"),
        "{read:?}"
    );
    assert_eq!("open".parse::<ItemState>().ok(), Some(ItemState::Open));
}

#[tokio::test]
async fn boolean_columns_hold_only_zero_or_one() {
    let (_folder, mut store, _key) = store_with_session("booleans").await;

    let written = sqlx::query("UPDATE session_histories SET replaced = 2")
        .execute(&mut store.connection)
        .await;

    assert!(written.is_err(), "a boolean CHECK refuses 2");
}
