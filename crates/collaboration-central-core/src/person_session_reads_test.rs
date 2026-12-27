use super::like_contains_pattern;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn later_person_session_pages_seek_to_the_registration_position() {
    use central_engine_test_support::sqlite::{database, key};
    use sqlx::Row;

    let mut db = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    let sql = super::SELECT_READABLE_SESSIONS_AFTER;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .bind(serde_json::to_string(&[key(20)]).unwrap())
        .bind(key(3))
        .bind("")
        .bind("")
        .bind("")
        .bind("")
        .bind("2026-12-10T10:00:00.000Z")
        .bind(key(60))
        .bind(51_i64)
        .fetch_all(&mut db)
        .await
        .unwrap();
    let steps: Vec<_> = plan
        .iter()
        .map(|row| row.get::<&str, _>("detail"))
        .collect();
    assert!(
        steps.iter().any(|step| {
            step.starts_with("SEARCH s USING INDEX actor_machine_sessions_by_registered ")
                && step.contains("registered_at")
                && step.contains('<')
        }),
        "{steps:?}"
    );
    assert!(
        !steps.iter().any(|step| step.starts_with("SCAN s ")),
        "{steps:?}"
    );
    assert!(
        !steps.iter().any(|step| step.contains("TEMP B-TREE")),
        "{steps:?}"
    );
}

/// A title filter is a literal substring: `%`, `_` and `\` in it match
/// themselves, never any text.
#[test]
fn title_filter_escapes_every_like_wildcard() {
    assert_eq!(like_contains_pattern("ship"), "%ship%");
    assert_eq!(like_contains_pattern("50%_done\\"), "%50\\%\\_done\\\\%");
    assert_eq!(like_contains_pattern("%"), "%\\%%");
}
