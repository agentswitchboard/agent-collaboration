//! What reading one session's own title, and the titles owed to Central, costs as the log fills
//! with other sessions' titles; that each read answers with the right titles; and that a damaged
//! title row is refused.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use sqlx::Row;

use super::{SESSION_TITLE_MAX_BYTES, UNPUBLISHED_TITLES};
use crate::{
    SessionLogEventPayload, SessionLogGroupMember, SessionLogKey, SessionLogStore,
    SessionLogStoreError, StoredTitle,
    session_log_test_support::{AT_MS, event, store_with_session},
};

const RENAMED: &str = "Renamed by a person";

/// Renamed sessions already in the log before the session under test is renamed.
async fn insert_other_renamed_sessions(store: &mut SessionLogStore, sessions: i64) {
    // The unread rows a rename also writes are left out, so their references go unchecked.
    for statement in [
        "PRAGMA foreign_keys = OFF",
        "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM ids WHERE i < ?) \
         INSERT INTO session_headers (session_log_id, session_key, current_history_id, \
             created_at, updated_at) \
         SELECT printf('019abcde-f001-7a23-8b45-%012x', i), 'other-' || i, \
             printf('019abcde-f002-7a23-8b45-%012x', i), 1, 1 FROM ids",
        "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM ids WHERE i < ?) \
         INSERT INTO session_titles (title_row_id, session_log_id, title, title_event_id, \
             title_event_number, created_at, updated_at) \
         SELECT printf('019abcde-f003-7a23-8b45-%012x', i), \
             printf('019abcde-f001-7a23-8b45-%012x', i), 'Other title ' || i, \
             printf('019abcde-f004-7a23-8b45-%012x', i), 1, 1, 1 FROM ids",
        "PRAGMA foreign_keys = ON",
    ] {
        let query = sqlx::query(statement);
        let query = if statement.contains('?') {
            query.bind(sessions)
        } else {
            query
        };
        query
            .execute(store.connection.get().await.expect("writer connection"))
            .await
            .expect("other sessions");
    }
}

/// Central's list matches every title now in the log.
async fn settle_every_title(store: &mut SessionLogStore) {
    sqlx::query("UPDATE session_titles SET central_published_event_number = title_event_number")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("settled titles");
}

/// Renames the session `key` to [`RENAMED`] as the Router does.
async fn rename(store: &mut SessionLogStore, key: &SessionLogKey) {
    let renamed = event(
        store,
        SessionLogEventPayload::TitleChanged {
            title: RENAMED.to_owned(),
        },
    );
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![renamed],
            }],
            AT_MS,
        )
        .await
        .expect("rename");
}

/// Counts every SQLite VM step the store's connection takes from now on.
async fn count_vm_steps(store: &mut SessionLogStore) -> Arc<AtomicUsize> {
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&steps);
    store
        .connection
        .get()
        .await
        .expect("writer connection")
        .lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    steps
}

async fn stop_counting_vm_steps(store: &mut SessionLogStore) {
    store
        .connection
        .get()
        .await
        .expect("writer connection")
        .lock_handle()
        .await
        .expect("handle")
        .remove_progress_handler();
}

/// Wrong behavior rejected: reading one session's title walks every renamed session
/// (`SQLITE-COST-01`), or answers with another session's title.
#[tokio::test]
async fn reading_one_sessions_title_costs_the_same_however_many_sessions_were_renamed() {
    let mut costs = Vec::new();
    for others in [100, 5_000] {
        // Arrange: the session under test is renamed last, so a walk reaches it last.
        let (_folder, mut store, key) = store_with_session("renamed").await;
        insert_other_renamed_sessions(&mut store, others).await;
        rename(&mut store, &key).await;
        let steps = count_vm_steps(&mut store).await;

        // Act
        let hit = store.latest_title(&key).await.expect("hit");
        let hit_steps = steps.swap(0, Ordering::Relaxed);
        let miss = store
            .latest_title(&SessionLogKey::new("never-renamed"))
            .await
            .expect("miss");
        let miss_steps = steps.swap(0, Ordering::Relaxed);
        stop_counting_vm_steps(&mut store).await;

        // Assert the answers; the costs are compared once both sizes are read.
        assert_eq!(hit.map(|title| title.title).as_deref(), Some(RENAMED));
        assert_eq!(miss, None);
        eprintln!("other titles={others} VM steps [hit, miss] = [{hit_steps}, {miss_steps}]");
        costs.push([hit_steps, miss_steps]);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(
            *small > 0 && *large > 0 && *large < 2 * small,
            "VM steps at 100 and 5,000 other titles: {costs:?}"
        );
    }
}

/// Wrong behavior rejected: the retried publish walks every settled title each time it asks what
/// Central is owed (`SQLITE-COST-01`), returns a settled title, or misses the owed one.
#[tokio::test]
async fn reading_the_titles_owed_to_central_costs_the_same_however_many_are_settled() {
    let mut costs = Vec::new();
    for settled in [100, 5_000] {
        // Arrange
        let (_folder, mut store, key) = store_with_session("renamed").await;
        insert_other_renamed_sessions(&mut store, settled).await;
        settle_every_title(&mut store).await;

        // Act: nothing owed, then one rename owed.
        let steps = count_vm_steps(&mut store).await;
        let none_owed = store.unpublished_titles().await.expect("none owed").titles;
        let none_owed_steps = steps.load(Ordering::Relaxed);
        stop_counting_vm_steps(&mut store).await;
        rename(&mut store, &key).await;
        let renamed = store.latest_title(&key).await.expect("rename");
        let steps = count_vm_steps(&mut store).await;
        let one_owed = store.unpublished_titles().await.expect("one owed").titles;
        let one_owed_steps = steps.load(Ordering::Relaxed);
        stop_counting_vm_steps(&mut store).await;

        // Assert the answers; the costs are compared once both sizes are read.
        assert_eq!(none_owed, []);
        assert_eq!(one_owed, renamed.into_iter().collect::<Vec<_>>());
        assert!(one_owed.iter().all(StoredTitle::needs_publish));
        assert_eq!(
            one_owed
                .iter()
                .map(|owed| &owed.session_key)
                .collect::<Vec<_>>(),
            [&key]
        );
        eprintln!(
            "settled titles={settled} VM steps [none owed, one owed] = \
             [{none_owed_steps}, {one_owed_steps}]"
        );
        costs.push([none_owed_steps, one_owed_steps]);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(
            *small > 0 && *large > 0 && *large < 2 * small,
            "VM steps at 100 and 5,000 settled titles: {costs:?}"
        );
    }
}

/// Wrong behavior rejected: the filter and the partial index's predicate drift apart, so SQLite
/// reads the whole title table again.
#[tokio::test]
async fn the_titles_owed_to_central_are_read_through_their_partial_index() {
    // Arrange
    let (_folder, mut store, _key) = store_with_session("renamed").await;

    // Act
    let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {UNPUBLISHED_TITLES}"
    )))
    .fetch_all(store.connection.get().await.expect("writer connection"))
    .await
    .expect("plan")
    .iter()
    .map(|step| step.get("detail"))
    .collect();

    // Assert: the walk is over the partial index, which holds owed titles only.
    eprintln!("{plan:#?}");
    assert_eq!(
        plan,
        [
            "SCAN titles USING INDEX idx_session_titles_unpublished",
            "SEARCH headers USING INDEX sqlite_autoindex_session_headers_1 (session_log_id=?)",
        ]
    );
}

/// Wrong behavior rejected: a stored counter that is not a number stops the task that reads the
/// title, instead of being refused to it.
#[tokio::test]
async fn a_damaged_title_row_is_refused() {
    // Arrange
    let (_folder, mut store, key) = store_with_session("renamed").await;
    rename(&mut store, &key).await;
    sqlx::query("UPDATE session_titles SET title_event_number = 'not a number'")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("damage");
    insert_other_renamed_sessions(&mut store, 1).await;

    // Act
    let one = store.latest_title(&key).await;
    let owed = store.unpublished_titles().await;

    // Assert
    assert!(
        matches!(one, Err(SessionLogStoreError::Store { .. })),
        "{one:?}"
    );
    let batch = owed.expect("the good title survives");
    assert_eq!(batch.skipped.unreadable, 1);
    assert_eq!(batch.skipped.invalid, 0);
    assert_eq!(batch.titles.len(), 1);
    assert_eq!(batch.titles[0].title, "Other title 1");
}

/// Writes `title` over the log's one stored title, as no rename could.
async fn overwrite_stored_title(store: &mut SessionLogStore, title: &str) {
    let changed = sqlx::query("UPDATE session_titles SET title = ?")
        .bind(title)
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("overwritten title");
    assert_eq!(changed.rows_affected(), 1);
}

/// The local title and Central's publication limit are independent.
#[tokio::test]
async fn legacy_titles_stay_local_and_the_longest_valid_title_is_publishable() {
    // Arrange
    let (_folder, mut store, key) = store_with_session("renamed").await;
    rename(&mut store, &key).await;
    let longest = "é".repeat(SESSION_TITLE_MAX_BYTES / 2);
    assert_eq!(longest.len(), 1_024);

    // Act and assert: the longest title is read by both reads.
    overwrite_stored_title(&mut store, &longest).await;
    let one = store.latest_title(&key).await.expect("longest title");
    let owed = store.unpublished_titles().await.expect("longest title");
    assert_eq!(one.map(|title| title.title), Some(longest.clone()));
    assert_eq!(
        owed.titles
            .into_iter()
            .map(|title| title.title)
            .collect::<Vec<_>>(),
        [longest]
    );

    // Act and assert: every title outside the rule remains local.
    for refused in [
        String::new(),
        "a".repeat(1_025),
        // One character crosses the limit: 1,023 bytes, then two more.
        format!("{}é", "a".repeat(1_023)),
        "Before\0after".to_owned(),
    ] {
        overwrite_stored_title(&mut store, &refused).await;
        let one = store
            .latest_title(&key)
            .await
            .expect("read")
            .expect("local");
        assert_eq!(one.title, refused);
        assert!(!one.needs_publish());
        let batch = store.unpublished_titles().await.expect("batch");
        assert!(batch.titles.is_empty());
        assert_eq!(batch.skipped.invalid, 1);
        assert_eq!(batch.skipped.unreadable, 0);
    }
}
