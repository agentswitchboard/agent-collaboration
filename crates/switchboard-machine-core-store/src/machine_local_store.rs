//! machine_local.sqlite: the Router core's own Mac state for outbox, inbox,
//! and schedule attempts. Machine identity and encrypted credentials live in
//! `credentials.sqlite`, and provider operations stay in `provider-operations.sqlite`.
//! Stock sqlx-sqlite with its own migrations; every write goes through one signalled transaction.
use sqlite_storage_maintenance::{
    CommitSignal, SignaledTransaction, TransactionStart, configure_new_database_options,
    prepare_existing_database, sqlite_total_changes,
};
use sqlx::{
    Connection, SqliteConnection,
    migrate::MigrateError,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{path::Path, time::Duration};
use tokio::time::{Instant, sleep_until, timeout_at};

const BUSY_TIMEOUT: Duration = Duration::from_secs(1);
const CONNECT_RETRY_PAUSE: Duration = Duration::from_millis(15);
const MAX_CONNECT_ATTEMPTS: usize = 64;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// The file's name in the Router's state directory.
pub const MACHINE_LOCAL_DATABASE: &str = "machine_local.sqlite";

#[derive(Debug, thiserror::Error)]
pub enum MachineLocalStoreError {
    #[error("machine-local storage unavailable")]
    Database(#[from] sqlx::Error),
    #[error("machine-local migration failed")]
    Migration(#[from] MigrateError),
    #[error("machine-local storage maintenance failed")]
    StorageMaintenance(#[from] sqlite_storage_maintenance::SqliteStorageMaintenanceError),
    #[error("legacy machine identity rescue into credentials.sqlite failed")]
    LegacyCredentialMigration(#[from] switchboard_credentials_store::CredentialsStoreError),
}

pub struct MachineLocalStore {
    connection: Option<SqliteConnection>,
    reconnect_options: sqlx::sqlite::SqliteConnectOptions,

    #[cfg(any(test, feature = "test-support"))]
    page_limit: Option<u32>,
    commits: CommitSignal,
}

impl MachineLocalStore {
    /// Opens (creating if missing) and migrates the database. It lives in the
    /// Router's private state directory, like provider-operations.sqlite.
    pub async fn open(path: &Path) -> Result<Self, MachineLocalStoreError> {
        Self::open_with_busy_callback(path, || {}).await
    }

    async fn open_with_busy_callback(
        path: &Path,
        on_first_busy: impl FnOnce(),
    ) -> Result<Self, MachineLocalStoreError> {
        let options = configure_new_database_options(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Full)
                .busy_timeout(BUSY_TIMEOUT),
            path,
        )?;
        let mut connection = connect_machine_database(&options, on_first_busy).await?;
        prepare_existing_database(&mut connection, path).await?;
        let had_legacy_machine_identity = sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'machine_identity' LIMIT 1",
        )
        .fetch_optional(&mut connection)
        .await?
        .is_some();
        let scrub_pending_before: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut connection)
            .await?;
        if had_legacy_machine_identity {
            sqlx::query("PRAGMA secure_delete = ON")
                .execute(&mut connection)
                .await?;
            switchboard_credentials_store::rescue_legacy_machine_identity_from_path(path).await?;
        }
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        MIGRATOR.run_direct(None, &mut *transaction, false).await?;
        if had_legacy_machine_identity {
            sqlx::query("PRAGMA user_version = 1")
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        if had_legacy_machine_identity || scrub_pending_before == 1 {
            scrub_dropped_credential_pages(&mut connection).await?;
        }
        Ok(Self {
            connection: Some(connection),
            reconnect_options: options.create_if_missing(false),

            #[cfg(any(test, feature = "test-support"))]
            page_limit: None,
            commits: CommitSignal::new(),
        })
    }

    /// The one transaction function: it signals [`Self::subscribe_commits`]
    /// only after a commit that changed rows.
    pub(crate) async fn transaction(
        &mut self,
        start: TransactionStart,
    ) -> Result<SignaledTransaction<'_, sqlx::Sqlite>, sqlx::Error> {
        self.ensure_connection().await?;
        let transaction = self
            .connection
            .as_mut()
            .ok_or(sqlx::Error::PoolClosed)?
            .begin_with(start.statement())
            .await?;
        SignaledTransaction::counting(transaction, sqlite_total_changes, &self.commits).await
    }

    async fn ensure_connection(&mut self) -> Result<(), sqlx::Error> {
        if let Some(connection) = self.connection.as_mut() {
            if !sqlite_storage_maintenance::is_connection_stuck_in_transaction(connection).await? {
                return Ok(());
            }
            if let Some(stale) = self.connection.take() {
                stale.close().await?;
            }
        }

        let connection = connect_machine_database(&self.reconnect_options, || {}).await?;

        #[cfg(any(test, feature = "test-support"))]
        let connection = {
            let mut connection = connection;
            if let Some(limit) = self.page_limit {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "PRAGMA max_page_count = {limit}"
                )))
                .execute(&mut connection)
                .await?;
            }
            connection
        };
        self.connection = Some(connection);
        Ok(())
    }

    pub(crate) async fn connection_mut(&mut self) -> Result<&mut SqliteConnection, sqlx::Error> {
        self.ensure_connection().await?;
        self.connection.as_mut().ok_or(sqlx::Error::PoolClosed)
    }

    #[must_use]
    pub fn subscribe_commits(&self) -> tokio::sync::watch::Receiver<u64> {
        self.commits.subscribe()
    }

    pub async fn close(self) -> Result<(), MachineLocalStoreError> {
        if let Some(connection) = self.connection {
            connection.close().await?;
        }
        Ok(())
    }
}

async fn connect_machine_database(
    options: &SqliteConnectOptions,
    on_first_busy: impl FnOnce(),
) -> Result<SqliteConnection, sqlx::Error> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    let original = match SqliteConnection::connect_with(options).await {
        Err(error) if is_sqlite_busy(&error) => error,
        result => return result,
    };
    on_first_busy();

    // Promoting a rollback-journal database to WAL can skip SQLite's busy
    // handler because the pragma upgrades an existing read transaction.
    for _ in 1..MAX_CONNECT_ATTEMPTS {
        let retry_at = Instant::now() + CONNECT_RETRY_PAUSE;
        if retry_at >= deadline {
            break;
        }
        sleep_until(retry_at).await;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let retry_options = options.clone().busy_timeout(remaining);
        match timeout_at(deadline, SqliteConnection::connect_with(&retry_options)).await {
            Ok(Err(error)) if is_sqlite_busy(&error) => {}
            Ok(result) => return result,
            Err(_) => break,
        }
    }
    Err(original)
}

fn is_sqlite_busy(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|error| error.code().as_deref() == Some("5"))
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

#[cfg(test)]
#[path = "machine_local_store_test.rs"]
mod tests;
