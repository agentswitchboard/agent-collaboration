//! Compile-time SQLx verification of every workspace-collaboration and checkpoint query
//! against Central migration `0022`, plus SQLite `EXPLAIN QUERY PLAN` O(1) index proof.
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
        "src/workspace_collaboration_sql/select_collaboration_state_by_pair.sql",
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
        opt_text,
        limit
    );
    let _ = sqlx::query_file!(
        "src/workspace_collaboration_sql/list_shared_threads_by_host.sql",
        ws_a,
        opt_text,
        opt_text,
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
async fn shared_thread_discovery_uses_invited_index_without_scanning_table() {
    let mut connection =
        database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    let plan_sql = concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("workspace_collaboration_sql/list_shared_threads_by_invited.sql")
    );
    let rows = sqlx::query(plan_sql)
        .bind("019f0000-0000-7000-8000-000000000002")
        .bind(None::<String>)
        .bind(None::<String>)
        .bind(51_i64)
        .fetch_all(&mut connection)
        .await
        .unwrap();
    let details: Vec<String> = rows
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect();
    let joined = details.join(" | ");
    assert!(
        joined.contains("USING INDEX workspace_shared_threads_by_invited"),
        "expected indexed lookup on workspace_shared_threads_by_invited, got: {joined}"
    );
    assert!(
        !joined.contains("SCAN "),
        "shared thread discovery must never full-scan: {joined}"
    );
}
