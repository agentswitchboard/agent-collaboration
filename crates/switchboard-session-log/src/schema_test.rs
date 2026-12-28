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
    .fetch_all(store.connection.get().await.expect("writer connection"))
    .await
    .expect("tables");

    let save_busy_wait_ms: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
        .fetch_one(store.connection.get().await.expect("writer connection"))
        .await
        .expect("busy timeout");

    assert_eq!(durability.journal_mode, "wal");
    assert_eq!(durability.synchronous, 2, "synchronous = FULL");
    assert!(durability.fullfsync, "fullfsync on");
    assert!(durability.checkpoint_fullfsync, "checkpoint_fullfsync on");
    assert_eq!(
        save_busy_wait_ms, 50,
        "after the schema is applied, each save waits one attempt's share of A19"
    );
    assert_eq!(
        tables,
        [
            "approval_waits",
            "session_attachments",
            "session_body_blobs",
            "session_command_receipts",
            "session_drafts",
            "session_events",
            "session_fork_origins",
            "session_headers",
            "session_histories",
            "session_items",
            "session_search_entries",
            "session_search_index",
            "session_sender_order",
            "session_titles",
            "session_turns",
            "session_waiting_prompts",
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
        .execute(store.connection.get().await.expect("writer connection"))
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
async fn a_stored_event_or_history_id_that_is_not_a_uuidv7_is_refused_on_read() {
    let (_folder, mut store, key) = store_with_session("bad-ids").await;
    let item = assistant_message("item-1", 1, "text");
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event(&store, SessionLogEventPayload::ItemOpened { item })],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    let head = store.head(&key).await.expect("head").expect("session");
    let readable = store.events_after(&head.history_id, 0, 10).await;
    // Rows rewritten past their foreign keys, as a damaged file could hold.
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("foreign keys off");
    // A version 4 UUID where the log keeps only the UUIDv7s it minted.
    sqlx::query("UPDATE session_events SET event_id = '0f8fad5b-d9cb-469f-a165-70867728950e'")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("rewrite the event id");
    let bad_event_id = store.events_after(&head.history_id, 0, 10).await;
    // The history's own id, as upper-case text: still a UUIDv7, but not the text the log wrote.
    let shouted = head.history_id.as_str().to_uppercase();
    sqlx::query("UPDATE session_histories SET history_id = ? WHERE history_id = ?")
        .bind(&shouted)
        .bind(head.history_id.as_str())
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("rewrite the history id");
    sqlx::query("UPDATE session_headers SET current_history_id = ?")
        .bind(&shouted)
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("point the header at it");
    let bad_history_id = store.head(&key).await;

    assert_eq!(readable.map(|events| events.len()).ok(), Some(1));
    assert!(
        matches!(
            bad_event_id,
            Err(SessionLogStoreError::InvalidRow("event_id"))
        ),
        "{bad_event_id:?}"
    );
    assert!(
        matches!(
            bad_history_id,
            Err(SessionLogStoreError::InvalidRow("history_id"))
        ),
        "{bad_history_id:?}"
    );
}

#[tokio::test]
async fn a_stored_event_id_with_version_7_but_not_the_rfc_variant_is_refused_on_read() {
    let (_folder, mut store, key) = store_with_session("bad-variant").await;
    let item = assistant_message("item-1", 1, "text");
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event(&store, SessionLogEventPayload::ItemOpened { item })],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    let head = store.head(&key).await.expect("head").expect("session");
    let minted: String = sqlx::query_scalar("SELECT event_id FROM session_events")
        .fetch_one(store.connection.get().await.expect("writer connection"))
        .await
        .expect("the minted id");
    // The same id with its variant nibble set to `c` (110x, not RFC 4122): still lowercase,
    // hyphenated and version 7, so only the variant check refuses it.
    let mut other_variant = minted.clone();
    other_variant.replace_range(19..20, "c");
    let parsed = uuid::Uuid::try_parse(&other_variant).expect("still parses");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("foreign keys off");
    sqlx::query("UPDATE session_events SET event_id = ?")
        .bind(&other_variant)
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("rewrite the event id");

    let read = store.events_after(&head.history_id, 0, 10).await;

    assert_eq!(parsed.get_version(), Some(uuid::Version::SortRand));
    assert_ne!(parsed.get_variant(), uuid::Variant::RFC4122);
    assert_eq!(parsed.hyphenated().to_string(), other_variant);
    assert!(
        matches!(read, Err(SessionLogStoreError::InvalidRow("event_id"))),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_stored_boolean_other_than_zero_or_one_is_refused_never_read_as_false() {
    let (_folder, mut store, key) = store_with_session("bad-flag").await;
    let before = store.head(&key).await.expect("head").expect("session");
    // A row written past the boolean CHECK, as a damaged file could hold.
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("checks off");
    sqlx::query("UPDATE session_histories SET start_may_be_missing = 2")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("write 2");

    let read = store.head(&key).await;

    assert!(!before.start_may_be_missing);
    assert!(
        matches!(
            read,
            Err(SessionLogStoreError::InvalidRow("start_may_be_missing"))
        ),
        "{read:?}"
    );
}

#[tokio::test]
async fn boolean_columns_hold_only_zero_or_one() {
    let (_folder, mut store, _key) = store_with_session("booleans").await;

    let written = sqlx::query("UPDATE session_histories SET replaced = 2")
        .execute(store.connection.get().await.expect("writer connection"))
        .await;

    assert!(written.is_err(), "a boolean CHECK refuses 2");
}
