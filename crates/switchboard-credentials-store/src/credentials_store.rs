//! Dedicated `credentials.sqlite` (`0600`) storage lifecycle.

use router_clock::{RuntimeClock, timeout_at};
use sqlite_storage_maintenance::{
    CommitSignal, SignaledTransaction, TransactionStart, configure_new_database_options,
    prepare_existing_database, sqlite_total_changes,
};
use sqlx::{
    Connection, SqliteConnection,
    migrate::MigrateError,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    legacy_migration::rescue_legacy_machine_identity_into_connection,
    private_file_guard::{PrivateFileError, prepare_private_database, verify_post_open_identity},
};

const BUSY_TIMEOUT: Duration = Duration::from_secs(1);
const CONNECT_RETRY_PAUSE: Duration = Duration::from_millis(15);
const MAX_CONNECT_ATTEMPTS: usize = 64;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// The private credentials database filename in the Router's state directory.
pub const CREDENTIALS_DATABASE: &str = "credentials.sqlite";

/// Legacy machine database name inspected once during one-time upgrade rescue.
pub(crate) const LEGACY_MACHINE_LOCAL_DATABASE: &str = "machine_local.sqlite";

#[derive(Debug, thiserror::Error)]
pub enum CredentialsStoreError {
    #[error("credentials database and its SQLite sidecars must be regular private files")]
    InvalidDatabasePath,
    #[error("credentials database filesystem operation failed")]
    Filesystem(#[from] io::Error),
    #[error("credentials storage unavailable")]
    Database(#[from] sqlx::Error),
    #[error("credentials migration failed")]
    Migration(#[from] MigrateError),
    #[error("credentials storage maintenance failed")]
    StorageMaintenance(#[from] sqlite_storage_maintenance::SqliteStorageMaintenanceError),
    #[error("legacy credential rescue refused corrupt source data: {0}")]
    LegacyMigrationCorrupt(String),
    #[error("legacy credential rescue detected conflicting destination data: {0}")]
    LegacyMigrationConflict(String),
}

impl From<PrivateFileError> for CredentialsStoreError {
    fn from(error: PrivateFileError) -> Self {
        match error {
            PrivateFileError::InvalidPath => Self::InvalidDatabasePath,
            PrivateFileError::Io(source) => Self::Filesystem(source),
        }
    }
}

pub struct CredentialsStore {
    connection: Option<SqliteConnection>,
    reconnect_options: sqlx::sqlite::SqliteConnectOptions,
    expected_identity: crate::private_file_guard::FileIdentity,
    #[cfg(any(test, feature = "test-support"))]
    page_limit: Option<u32>,
    pub(crate) database_path: PathBuf,
    commits: CommitSignal,
    pub(crate) binding_writes: tokio::sync::broadcast::Sender<Option<workspace_ids::SessionId>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) credential_save_fault: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) credential_receipt_fault: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) credential_reopen_fault: std::sync::atomic::AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) credential_reopens: std::sync::atomic::AtomicUsize,
}

impl CredentialsStore {
    /// Opens (creating with mode `0600` if missing) and migrates `credentials.sqlite`
    /// using a single SQLite connection attempt (relying on SQLite's `busy_timeout`,
    /// with no Rust wall-clock retries). Callers with a [`RuntimeClock`] should use
    /// [`Self::open_with_clock`].
    pub async fn open(path: &Path) -> Result<Self, CredentialsStoreError> {
        Self::open_internal(path, None, || {}).await
    }

    /// Opens (creating with mode `0600` if missing) and migrates `credentials.sqlite`
    /// using the supplied injected [`RuntimeClock`] for busy-retry deadlines and waits.
    pub async fn open_with_clock(
        path: &Path,
        clock: &dyn RuntimeClock,
    ) -> Result<Self, CredentialsStoreError> {
        Self::open_internal(path, Some(clock), || {}).await
    }

    /// Opens `<directory>/credentials.sqlite` without Rust wall-clock retries,
    /// rescuing any legacy `machine_identity` row from sibling `machine_local.sqlite`
    /// if `credentials.sqlite` has not yet been seeded.
    pub async fn open_in_directory(directory: &Path) -> Result<Self, CredentialsStoreError> {
        let mut store = Self::open(&directory.join(CREDENTIALS_DATABASE)).await?;
        let legacy_machine_db = directory.join(LEGACY_MACHINE_LOCAL_DATABASE);
        rescue_legacy_machine_identity_into_connection(
            store.connection_mut().await?,
            &legacy_machine_db,
        )
        .await
        .map_err(CredentialsStoreError::from_legacy_error)?;
        Ok(store)
    }

    /// Opens `<directory>/credentials.sqlite` with an injected [`RuntimeClock`].
    pub async fn open_in_directory_with_clock(
        directory: &Path,
        clock: &dyn RuntimeClock,
    ) -> Result<Self, CredentialsStoreError> {
        let mut store = Self::open_with_clock(&directory.join(CREDENTIALS_DATABASE), clock).await?;
        let legacy_machine_db = directory.join(LEGACY_MACHINE_LOCAL_DATABASE);
        rescue_legacy_machine_identity_into_connection(
            store.connection_mut().await?,
            &legacy_machine_db,
        )
        .await
        .map_err(CredentialsStoreError::from_legacy_error)?;
        Ok(store)
    }

    async fn open_internal(
        path: &Path,
        clock: Option<&dyn RuntimeClock>,
        on_first_busy: impl FnOnce(),
    ) -> Result<Self, CredentialsStoreError> {
        let expected_identity = prepare_private_database(path)?;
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
        let mut connection = match clock {
            Some(clock) => connect_credentials_database(&options, clock, on_first_busy).await?,
            None => connect_credentials_database_without_clock(&options, on_first_busy).await?,
        };
        if let Err(error) = verify_post_open_identity(path, expected_identity) {
            let _ = connection.close().await;
            return Err(error.into());
        }
        prepare_existing_database(&mut connection, path).await?;
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        MIGRATOR.run_direct(None, &mut *transaction, false).await?;
        transaction.commit().await?;
        if let Err(error) = verify_post_open_identity(path, expected_identity) {
            let _ = connection.close().await;
            return Err(error.into());
        }
        Ok(Self {
            connection: Some(connection),
            reconnect_options: options.create_if_missing(false),
            expected_identity,
            #[cfg(any(test, feature = "test-support"))]
            page_limit: None,
            database_path: path.to_path_buf(),
            commits: CommitSignal::new(),
            binding_writes: tokio::sync::broadcast::channel(256).0,
            #[cfg(any(test, feature = "test-support"))]
            credential_save_fault: false,
            #[cfg(any(test, feature = "test-support"))]
            credential_receipt_fault: false,
            #[cfg(any(test, feature = "test-support"))]
            credential_reopen_fault: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            credential_reopens: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    #[must_use]
    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    pub(crate) async fn transaction(
        &mut self,
        start: TransactionStart,
    ) -> Result<SignaledTransaction<'_, sqlx::Sqlite>, sqlx::Error> {
        let (transaction, _) = self.transaction_with_signal(start).await?;
        Ok(transaction)
    }

    pub(crate) async fn transaction_with_signal(
        &mut self,
        start: TransactionStart,
    ) -> Result<(SignaledTransaction<'_, sqlx::Sqlite>, &CommitSignal), sqlx::Error> {
        self.ensure_connection().await?;
        let transaction = self
            .connection
            .as_mut()
            .ok_or(sqlx::Error::PoolClosed)?
            .begin_with(start.statement())
            .await?;
        let transaction =
            SignaledTransaction::counting(transaction, sqlite_total_changes, &self.commits).await?;
        Ok((transaction, &self.commits))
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
        verify_post_open_identity(&self.database_path, self.expected_identity)
            .map_err(|_| sqlx::Error::Protocol("credentials database identity changed".into()))?;
        let connection = SqliteConnection::connect_with(&self.reconnect_options).await?;
        if verify_post_open_identity(&self.database_path, self.expected_identity).is_err() {
            let _ = connection.close().await;
            return Err(sqlx::Error::Protocol(
                "credentials database identity changed".into(),
            ));
        }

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

    /// Hints are consumed only after the commit signal, under the store lock.
    /// A rollback can add a redundant lookup, never an uncommitted binding.
    pub fn subscribe_binding_writes(
        &self,
    ) -> tokio::sync::broadcast::Receiver<Option<workspace_ids::SessionId>> {
        self.binding_writes.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub async fn binding_cost_connection(
        &mut self,
    ) -> Result<&mut sqlx::SqliteConnection, sqlx::Error> {
        self.connection_mut().await
    }

    pub async fn close(self) -> Result<(), CredentialsStoreError> {
        if let Some(connection) = self.connection {
            connection.close().await?;
        }
        Ok(())
    }
}

impl CredentialsStoreError {
    pub(crate) fn from_legacy_error(error: crate::legacy_migration::LegacyRescueError) -> Self {
        match error {
            crate::legacy_migration::LegacyRescueError::InvalidPath => Self::InvalidDatabasePath,
            crate::legacy_migration::LegacyRescueError::Io(source) => Self::Filesystem(source),
            crate::legacy_migration::LegacyRescueError::Database(source) => Self::Database(source),
            crate::legacy_migration::LegacyRescueError::Corrupt(detail) => {
                Self::LegacyMigrationCorrupt(detail)
            }
            crate::legacy_migration::LegacyRescueError::Conflict(detail) => {
                Self::LegacyMigrationConflict(detail)
            }
        }
    }
}

async fn connect_credentials_database_without_clock(
    options: &SqliteConnectOptions,
    on_first_busy: impl FnOnce(),
) -> Result<SqliteConnection, sqlx::Error> {
    let original = match SqliteConnection::connect_with(options).await {
        Err(error) if is_sqlite_busy(&error) => error,
        result => return result,
    };
    on_first_busy();
    for _ in 1..MAX_CONNECT_ATTEMPTS {
        tokio::task::yield_now().await;
        match SqliteConnection::connect_with(options).await {
            Err(error) if is_sqlite_busy(&error) => {}
            result => return result,
        }
    }
    Err(original)
}

async fn connect_credentials_database(
    options: &SqliteConnectOptions,
    clock: &dyn RuntimeClock,
    on_first_busy: impl FnOnce(),
) -> Result<SqliteConnection, sqlx::Error> {
    let deadline = clock.monotonic_now().after(BUSY_TIMEOUT);
    let original = match SqliteConnection::connect_with(options).await {
        Err(error) if is_sqlite_busy(&error) => error,
        result => return result,
    };
    on_first_busy();

    for _ in 1..MAX_CONNECT_ATTEMPTS {
        let retry_at = clock.monotonic_now().after(CONNECT_RETRY_PAUSE);
        if retry_at >= deadline {
            break;
        }
        clock.sleep_until(retry_at).await;
        let remaining = deadline.saturating_duration_since(clock.monotonic_now());
        if remaining.is_zero() {
            break;
        }
        let retry_options = options.clone().busy_timeout(remaining);
        match timeout_at(
            clock,
            deadline,
            SqliteConnection::connect_with(&retry_options),
        )
        .await
        {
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

#[cfg(test)]
#[path = "credentials_store_test.rs"]
mod tests;
