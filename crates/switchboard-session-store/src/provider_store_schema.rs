//! Post-migration cleanup and schema checks before opening the store to callers.
use crate::ProviderOperationStoreError;
use sqlite_storage_maintenance::{configure_new_database_options, prepare_existing_database};
use sqlx::{
    Connection, Row, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{path::Path, time::Duration};

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const EXPECTED_COLUMNS: [&str; 18] = [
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
    "caller_central_session_id",
    "turn_id",
    "history_id",
];

pub(super) async fn open_migrated_connection(
    path: &Path,
) -> Result<(SqliteConnection, SqliteConnectOptions), ProviderOperationStoreError> {
    let options = configure_new_database_options(
        SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(1)),
        path,
    )?;
    let mut connection = SqliteConnection::connect_with(&options).await?;
    prepare_existing_database(&mut connection, path).await?;
    let had_legacy_secret_column = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM pragma_table_info('provider_session_records')
         WHERE name = 'central_secret_sealed'
         LIMIT 1",
    )
    .fetch_optional(&mut connection)
    .await?
    .is_some();
    let scrub_pending_before: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut connection)
        .await?;
    if had_legacy_secret_column {
        sqlx::query("PRAGMA secure_delete = ON")
            .execute(&mut connection)
            .await?;
        switchboard_credentials_store::rescue_legacy_provider_secrets_from_path(path).await?;
    }
    let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
    MIGRATOR.run_direct(None, &mut *transaction, false).await?;
    if had_legacy_secret_column {
        sqlx::query("PRAGMA user_version = 1")
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    if had_legacy_secret_column || scrub_pending_before == 1 {
        scrub_dropped_credential_pages(&mut connection).await?;
    }
    validate_schema(&mut connection).await?;
    Ok((connection, options))
}

async fn scrub_dropped_credential_pages(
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

async fn validate_schema(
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
