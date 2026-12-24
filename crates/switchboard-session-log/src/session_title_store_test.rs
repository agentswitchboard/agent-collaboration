//! What reading one session's own title costs as the log fills with other sessions' titles,
//! and that it answers only for the session asked about.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::{
    SessionLogEventPayload, SessionLogGroupMember, SessionLogKey, SessionLogStore,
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
            .execute(&mut store.connection)
            .await
            .expect("other sessions");
    }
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
        let renamed = event(
            &store,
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
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&steps);
        store
            .connection
            .lock_handle()
            .await
            .expect("handle")
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });

        // Act
        let hit = store.latest_title(&key).await.expect("hit");
        let hit_steps = steps.swap(0, Ordering::Relaxed);
        let miss = store
            .latest_title(&SessionLogKey::new("never-renamed"))
            .await
            .expect("miss");
        let miss_steps = steps.swap(0, Ordering::Relaxed);
        store
            .connection
            .lock_handle()
            .await
            .expect("handle")
            .remove_progress_handler();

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
