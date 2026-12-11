//! Another connection holding the log file's write lock, so the writer's next save fails busy
//! and it reports recording behind until a later save succeeds.

use sqlx::Connection as _;

/// Takes the file's write lock from a connection of its own; held until released.
pub async fn lock_the_file(path: &std::path::Path) -> sqlx::SqliteConnection {
    let mut holder = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("second connection");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("the other connection takes the write lock");
    holder
}

/// Releases the lock and closes the other connection.
pub async fn unlock_the_file(mut holder: sqlx::SqliteConnection) {
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("lock released");
    holder.close().await.expect("close");
}
