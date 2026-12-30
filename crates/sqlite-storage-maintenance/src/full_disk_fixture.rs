//! Exercise SQLite's own automatic rollback inside a selected store write.
use sqlx::SqliteConnection;

pub async fn cap_write(
    db: &mut SqliteConnection,
    action: &'static str,
) -> Result<u32, sqlx::Error> {
    sqlx::query("CREATE TABLE IF NOT EXISTS full_probe(payload BLOB)")
        .execute(&mut *db)
        .await?;
    // Callers supply a literal trigger action and table, never a row value.
    let trigger = sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER force_full AFTER {action} BEGIN INSERT INTO full_probe VALUES (zeroblob(4194304)); END"
    ));
    sqlx::query(trigger).execute(&mut *db).await?;
    sqlx::query_scalar("PRAGMA max_page_count = 1")
        .fetch_one(db)
        .await
}

pub async fn lift_cap_and_check_rollback(db: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query("PRAGMA max_page_count = 1073741823")
        .execute(&mut *db)
        .await?;
    sqlx::query("DROP TRIGGER force_full")
        .execute(&mut *db)
        .await?;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM full_probe")
        .fetch_one(&mut *db)
        .await?;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(db)
        .await?;
    if rows != 0 || integrity != "ok" {
        return Err(sqlx::Error::Protocol(format!(
            "full disk rollback left {rows} rows, integrity {integrity}"
        )));
    }
    Ok(())
}
