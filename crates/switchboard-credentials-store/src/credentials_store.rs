//! Dedicated `credentials.sqlite` (`0600`) storage lifecycle.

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
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, sleep_until, timeout_at};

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
}

pub struct CredentialsStore {
    pub(crate) connection: SqliteConnection,
    pub(crate) database_path: PathBuf,
    commits: CommitSignal,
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
    /// Opens (creating with mode `0600` if missing) and migrates `credentials.sqlite`.
    pub async fn open(path: &Path) -> Result<Self, CredentialsStoreError> {
        Self::open_with_busy_callback(path, || {}).await
    }

    /// Opens `<directory>/credentials.sqlite`, rescuing any legacy `machine_identity` row
    /// from sibling `machine_local.sqlite` if `credentials.sqlite` has not yet been seeded.
    pub async fn open_in_directory(directory: &Path) -> Result<Self, CredentialsStoreError> {
        let mut store = Self::open(&directory.join(CREDENTIALS_DATABASE)).await?;
        let legacy_machine_db = directory.join(LEGACY_MACHINE_LOCAL_DATABASE);
        crate::legacy_migration::rescue_legacy_machine_identity_into_store(
            &mut store,
            &legacy_machine_db,
        )
        .await?;
        Ok(store)
    }

    async fn open_with_busy_callback(
        path: &Path,
        on_first_busy: impl FnOnce(),
    ) -> Result<Self, CredentialsStoreError> {
        ensure_private_database_files(path)?;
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
        let mut connection = connect_credentials_database(&options, on_first_busy).await?;
        prepare_existing_database(&mut connection, path).await?;
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        MIGRATOR.run_direct(None, &mut *transaction, false).await?;
        transaction.commit().await?;
        tighten_database_sidecar_permissions(path)?;
        Ok(Self {
            connection,
            database_path: path.to_path_buf(),
            commits: CommitSignal::new(),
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
        let transaction = self.connection.begin_with(start.statement()).await?;
        SignaledTransaction::counting(transaction, sqlite_total_changes, &self.commits).await
    }

    #[must_use]
    pub fn subscribe_commits(&self) -> tokio::sync::watch::Receiver<u64> {
        self.commits.subscribe()
    }

    pub async fn close(self) -> Result<(), CredentialsStoreError> {
        self.connection.close().await?;
        Ok(())
    }
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

fn ensure_private_database_files(path: &Path) -> Result<(), CredentialsStoreError> {
    for suffix in ["", "-wal", "-shm"] {
        let leaf = sidecar_path(path, suffix);
        match fs::symlink_metadata(&leaf) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(CredentialsStoreError::InvalidDatabasePath),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(CredentialsStoreError::Filesystem(error)),
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
        {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            }
            Err(error) => return Err(CredentialsStoreError::Filesystem(error)),
        }
    }
    tighten_database_sidecar_permissions(path)
}

fn tighten_database_sidecar_permissions(path: &Path) -> Result<(), CredentialsStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        for suffix in ["", "-wal", "-shm"] {
            let leaf = sidecar_path(path, suffix);
            match fs::symlink_metadata(&leaf) {
                Ok(metadata) if metadata.is_file() => {
                    if metadata.permissions().mode() & 0o777 != 0o600 {
                        fs::set_permissions(&leaf, fs::Permissions::from_mode(0o600))?;
                    }
                }
                Ok(_) => return Err(CredentialsStoreError::InvalidDatabasePath),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(CredentialsStoreError::Filesystem(error)),
            }
        }
    }
    Ok(())
}

async fn connect_credentials_database(
    options: &SqliteConnectOptions,
    on_first_busy: impl FnOnce(),
) -> Result<SqliteConnection, sqlx::Error> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    let original = match SqliteConnection::connect_with(options).await {
        Err(error) if is_sqlite_busy(&error) => error,
        result => return result,
    };
    on_first_busy();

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

#[cfg(test)]
#[path = "credentials_store_test.rs"]
mod tests;
