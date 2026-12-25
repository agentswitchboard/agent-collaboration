//! Post-migration cleanup and schema verification for the provider store.
use crate::ProviderOperationStoreError;
use sqlx::{Row, SqliteConnection};

const EXPECTED_COLUMNS: [&str; 15] = [
    "operation_id",
    "operation_kind",
    "binding_json",
    "target_service_id",
    "target_endpoint_id",
    "target_session_id",
    "stage",
    "effect",
    "reconciliation_state",
    "admitted_at_ms",
    "dispatched_at_ms",
    "terminal_at_ms",
    "updated_at_ms",
    "terminal_stop_reason",
    "antigravity_account_id",
];

pub(super) async fn scrub_dropped_credential_pages(
    connection: &mut SqliteConnection,
) -> Result<(), sqlx::Error> {
    verify_wal_checkpoint_truncate(connection).await?;
    sqlx::query("VACUUM").execute(&mut *connection).await?;
    verify_wal_checkpoint_truncate(connection).await?;
    sqlx::query("PRAGMA user_version = 0")
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn verify_wal_checkpoint_truncate(
    connection: &mut SqliteConnection,
) -> Result<(), sqlx::Error> {
    let (busy, log, checkpointed): (i64, i64, i64) =
        sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
            .fetch_one(&mut *connection)
            .await?;
    if busy != 0 || log != checkpointed {
        return Err(sqlx::Error::Protocol(format!(
            "legacy credential WAL checkpoint did not complete (busy={busy}, log={log}, checkpointed={checkpointed})"
        )));
    }
    Ok(())
}

pub(super) async fn validate_schema(
    connection: &mut SqliteConnection,
) -> Result<(), ProviderOperationStoreError> {
    // SQLite PRAGMA metadata has no stable SQLx compile-time column mapping;
    // every state-changing and state-reading provider query is checked at its call site.
    let columns = sqlx::query("PRAGMA table_info(provider_operations)")
        .fetch_all(connection)
        .await?
        .into_iter()
        .map(|row| row.try_get::<String, _>("name"))
        .collect::<Result<Vec<_>, _>>()?;
    if columns.iter().map(String::as_str).eq(EXPECTED_COLUMNS) {
        Ok(())
    } else {
        Err(ProviderOperationStoreError::InvalidRecord)
    }
}
