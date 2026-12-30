//! UW-22. A ping drains queued rollbacks before we decide whether SQLx's
//! transaction depth is stuck after SQLite rolled back a failed write.
use sqlx::{Connection, SqliteConnection};

pub async fn is_connection_stuck_in_transaction(
    connection: &mut SqliteConnection,
) -> Result<bool, sqlx::Error> {
    if !connection.is_in_transaction() {
        return Ok(false);
    }
    connection.ping().await?;
    Ok(connection.is_in_transaction())
}

pub async fn is_pool_connection_healthy_after_release(
    connection: &mut SqliteConnection,
) -> Result<bool, sqlx::Error> {
    Ok(!is_connection_stuck_in_transaction(connection).await?)
}
