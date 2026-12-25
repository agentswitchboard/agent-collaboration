use super::COMPACT_COMPLETED_EVENTS;
use sqlx::Row;

#[tokio::test]
async fn compaction_seeks_terminal_ranges_and_matching_acquisitions() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    crate::account_migrations::migrate(&pool).await.unwrap();
    let sql = sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {COMPACT_COMPLETED_EVENTS}"));
    let plan = sqlx::query(sql)
        .bind("responses")
        .bind(604_800_i64)
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>()
        .join("\n");
    eprintln!("{COMPACT_COMPLETED_EVENTS}\n{plan}");
    assert!(plan.contains("active_session_events_route_lookup (route_band=? AND account_id=? AND event_unix_seconds<?)"), "{plan}");
    assert!(
        plan.contains("active_session_events_route_lookup (route_band=? AND account_id>?)"),
        "{plan}"
    );
    assert!(plan.contains("active_session_events_reservation_terminal_lookup (route_band=? AND process_run_id=? AND reservation_id=? AND event_kind=? AND event_unix_seconds<?)"), "{plan}");
    assert!(plan.contains("USING INTEGER PRIMARY KEY"), "{plan}");
    for line in plan.lines() {
        assert!(
            !line.starts_with("SCAN active_session_events") && !line.starts_with("SCAN acquired"),
            "{plan}"
        );
    }
}
