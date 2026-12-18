use super::{
    COUNT_OLD_KEK_ROWS_SQL, FENCED_INSERT_KEY_SQL, FENCED_REWRAP_KEY_SQL, SELECT_OLD_KEK_ROWS_SQL,
};
use sqlx::{Connection, Row};

#[tokio::test]
async fn genesis_index_keeps_rotation_off_full_key_scans() {
    let mut db = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    for sql in [
        COUNT_OLD_KEK_ROWS_SQL,
        SELECT_OLD_KEK_ROWS_SQL,
        FENCED_REWRAP_KEY_SQL,
        FENCED_INSERT_KEY_SQL,
    ] {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(&mut db)
            .await
            .unwrap();
        let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
        let target = if sql == FENCED_INSERT_KEY_SQL {
            "org_kek_commit_floor"
        } else {
            "ticket_signing_keys"
        };
        assert!(
            details
                .iter()
                .any(|d| d.starts_with(&format!("SEARCH {target} USING ")) && d.contains("INDEX")),
            "{sql}: {details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|d| d.starts_with("SCAN ticket_signing_keys")),
            "{sql}: {details:?}"
        );
    }
}
