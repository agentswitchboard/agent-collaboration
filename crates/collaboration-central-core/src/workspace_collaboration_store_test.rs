//! Compile-time SQLx verification of every workspace-collaboration and checkpoint query
//! against Central migration `0022`, SQLite `EXPLAIN QUERY PLAN` O(1) index proof (both
//! first-page and cursor-page), and lossless multi-peer shared-thread pagination proof.
use central_engine_test_support::sqlite::database;
use sqlx::Row;

#[test]
fn every_workspace_collaboration_query_matches_central_schema() {
    let ws_a = "019f0000-0000-7000-8000-000000000001";
    let ws_b = "019f0000-0000-7000-8000-000000000002";
    let collab_id = "019f0000-0000-7000-8000-000000000010";
    let thread_id = "019f0000-0000-7000-8000-000000000020";
    let person_id = "019f0000-0000-7000-8000-000000000030";
    let machine_id = "019f0000-0000-7000-8000-000000000040";
    let session_id = "session-1";
    let state = "proposed";
    let opt_text: Option<&str> = None;
    let ts = "2026-12-03T10:00:00.000Z";
    let limit: i64 = 51;

    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/select_workspace_exists.sql",
        ws_a
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/select_collaboration_by_id.sql",
        collab_id
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/select_collaboration_by_pair.sql",
        ws_a,
        ws_b
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/insert_collaboration.sql",
        collab_id,
        ws_a,
        ws_b,
        state,
        ws_a,
        person_id,
        opt_text,
        opt_text,
        opt_text,
        opt_text,
        opt_text,
        opt_text,
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/update_collaboration_transition.sql",
        state,
        opt_text,
        opt_text,
        opt_text,
        opt_text,
        opt_text,
        opt_text,
        ts,
        collab_id,
        state
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/list_collaborations_for_workspace.sql",
        ws_a,
        opt_text,
        opt_text,
        limit
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/select_shared_thread_exists.sql",
        ws_a,
        thread_id,
        ws_b
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/insert_shared_thread.sql",
        ws_a,
        thread_id,
        ws_b,
        collab_id,
        person_id,
        ts,
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/delete_shared_thread.sql",
        ws_a,
        thread_id,
        ws_b
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/list_shared_threads_by_invited.sql",
        ws_b,
        opt_text,
        limit
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/list_shared_threads_by_invited_after.sql",
        ws_b,
        opt_text,
        thread_id,
        ws_a,
        ws_b,
        limit
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/list_shared_threads_by_host.sql",
        ws_a,
        opt_text,
        limit
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/list_shared_threads_by_host_after.sql",
        ws_a,
        opt_text,
        thread_id,
        ws_a,
        ws_b,
        limit
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/select_session_home_workspace.sql",
        machine_id,
        session_id
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/select_machine_allowance_state.sql",
        machine_id,
        ws_a
    );
}

#[tokio::test]
async fn shared_thread_discovery_uses_invited_index_on_first_and_cursor_pages() {
    let mut connection =
        database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;

    let first_page_plan_sql = concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("workspace_collaboration_sql/list_shared_threads_by_invited.sql")
    );
    let first_rows = sqlx::query(first_page_plan_sql)
        .bind("019f0000-0000-7000-8000-000000000002")
        .bind(None::<String>)
        .bind(51_i64)
        .fetch_all(&mut connection)
        .await
        .unwrap();
    let first_joined = first_rows
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        first_joined.contains("USING INDEX workspace_shared_threads_by_invited"),
        "expected indexed lookup on first page, got: {first_joined}"
    );
    assert!(
        !first_joined.contains("SCAN "),
        "first page discovery must never full-scan: {first_joined}"
    );

    let cursor_page_plan_sql = concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("workspace_collaboration_sql/list_shared_threads_by_invited_after.sql")
    );
    let cursor_rows = sqlx::query(cursor_page_plan_sql)
        .bind("019f0000-0000-7000-8000-000000000002")
        .bind(None::<String>)
        .bind("019f0000-0000-7000-8000-000000000020")
        .bind("019f0000-0000-7000-8000-000000000001")
        .bind("019f0000-0000-7000-8000-000000000002")
        .bind(51_i64)
        .fetch_all(&mut connection)
        .await
        .unwrap();
    let cursor_joined = cursor_rows
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        cursor_joined.contains("USING INDEX workspace_shared_threads_by_invited"),
        "expected indexed lookup on cursor page, got: {cursor_joined}"
    );
    assert!(
        !cursor_joined.contains("SCAN "),
        "cursor page discovery must never full-scan: {cursor_joined}"
    );
}

#[tokio::test]
async fn shared_thread_composite_cursor_paginates_multi_peer_thread_losslessly() {
    let mut connection =
        database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    let ws_a = "019f0000-0000-7000-8000-000000000101";
    let ws_b = "019f0000-0000-7000-8000-000000000102";
    let ws_c = "019f0000-0000-7000-8000-000000000103";
    let collab_ab = "019f0000-0000-7000-8000-000000000110";
    let collab_ac = "019f0000-0000-7000-8000-000000000111";
    let thread_t = "019f0000-0000-7000-8000-000000000120";
    let person = "019f0000-0000-7000-8000-000000000130";
    let ts = "2026-12-03T10:00:00.000Z";

    for (ws, label) in [(ws_a, "Alpha"), (ws_b, "Beta"), (ws_c, "Gamma")] {
        sqlx::query(
            "INSERT INTO directory_workspaces (workspace_id, name, state, created_at, updated_at) VALUES (?1, ?2, 'active', ?3, ?3)",
        )
        .bind(ws)
        .bind(label)
        .bind(ts)
        .execute(&mut connection)
        .await
        .unwrap();
    }
    for (cid, peer) in [(collab_ab, ws_b), (collab_ac, ws_c)] {
        sqlx::query(include_str!(
            "workspace_collaboration_sql/insert_collaboration.sql"
        ))
        .bind(cid)
        .bind(ws_a)
        .bind(peer)
        .bind("active")
        .bind(ws_a)
        .bind(person)
        .bind(Some(peer))
        .bind(Some(person))
        .bind(Some(ts))
        .bind(None::<&str>)
        .bind(None::<&str>)
        .bind(None::<&str>)
        .bind(ts)
        .bind(ts)
        .execute(&mut connection)
        .await
        .unwrap();
        sqlx::query(include_str!(
            "workspace_collaboration_sql/insert_shared_thread.sql"
        ))
        .bind(ws_a)
        .bind(thread_t)
        .bind(peer)
        .bind(cid)
        .bind(person)
        .bind(ts)
        .bind(ts)
        .bind(ts)
        .execute(&mut connection)
        .await
        .unwrap();
    }

    // Page 1 (limit 1 -> fetch 2 to detect has_more): returns (ws_a, thread_t, ws_b).
    let page1 = sqlx::query(include_str!(
        "workspace_collaboration_sql/list_shared_threads_by_host.sql"
    ))
    .bind(ws_a)
    .bind(None::<&str>)
    .bind(2_i64)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(page1.len(), 2);
    let first_invited: String = page1[0].try_get("invited_workspace_id").unwrap();
    assert_eq!(first_invited, ws_b);

    // Page 2 with full composite cursor (thread_t, ws_a, ws_b): returns (ws_a, thread_t, ws_c)!
    let page2 = sqlx::query(include_str!(
        "workspace_collaboration_sql/list_shared_threads_by_host_after.sql"
    ))
    .bind(ws_a)
    .bind(None::<&str>)
    .bind(thread_t)
    .bind(ws_a)
    .bind(&first_invited)
    .bind(2_i64)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(page2.len(), 1);
    let second_invited: String = page2[0].try_get("invited_workspace_id").unwrap();
    assert_eq!(second_invited, ws_c);

    // Page 3 with cursor (thread_t, ws_a, ws_c): empty!
    let page3 = sqlx::query(include_str!(
        "workspace_collaboration_sql/list_shared_threads_by_host_after.sql"
    ))
    .bind(ws_a)
    .bind(None::<&str>)
    .bind(thread_t)
    .bind(ws_a)
    .bind(&second_invited)
    .bind(2_i64)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert!(page3.is_empty());
}

#[test]
fn unknown_stored_collaboration_state_is_corrupt_even_for_a_valid_pair() {
    use central_storage::{CorruptReason, ReadOutcome, SqlValue, StoreFailure};
    let rows = ReadOutcome {
        columns: vec!["state".into()],
        rows: vec![vec![SqlValue::Text("unrecognized".into())]],
    };
    assert!(
        matches!(super::decode_optional_collaboration(&rows),Err(StoreFailure::Corrupt {reason:CorruptReason::BadValue {column}}) if column=="workspace_collaborations.state")
    );
}
