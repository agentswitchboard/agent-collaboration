use sqlite_storage_maintenance::{configure_new_database_options, prepare_existing_database};
use sqlx::{
    Connection, SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{path::Path, sync::atomic::AtomicI64, time::Duration};
use tokio::sync::Mutex;

pub const HARNESS_ACCOUNTS_DATABASE: &str = "harness-accounts.sqlite";
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, thiserror::Error)]
pub enum AccountStoreError {
    #[error("cannot secure account database")]
    Permissions(#[from] std::io::Error),
    #[error("account database unavailable")]
    Database(#[from] sqlx::Error),
    #[error("account database initialization failed")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("account storage maintenance failed")]
    Maintenance(#[from] sqlite_storage_maintenance::SqliteStorageMaintenanceError),
}

pub struct AccountStore {
    pub(crate) connection: Mutex<SqliteConnection>,
    pub(crate) readers: SqlitePool,
    pub(crate) last_prune_day: AtomicI64,
    pub(crate) longest_window_ms: AtomicI64,
}
impl AccountStore {
    pub async fn open(path: &Path) -> Result<Self, AccountStoreError> {
        #[cfg(unix)]
        secure_file(path)?;
        let options = configure_new_database_options(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Full),
            path,
        )?;
        let mut connection = SqliteConnection::connect_with(&options).await?;
        prepare_existing_database(&mut connection, path).await?;
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        MIGRATOR.run_direct(None, &mut *transaction, false).await?;
        transaction.commit().await?;
        // Two small key reads may run together. SQLx requires a timeout, so
        // give a third caller a century to wait for a connection.
        let readers = SqlitePoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(100 * 365 * 24 * 60 * 60))
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(path)
                    .read_only(true)
                    .busy_timeout(Duration::from_millis(250)),
            )
            .await?;
        Ok(Self {
            readers,
            last_prune_day: AtomicI64::new(-1),
            longest_window_ms: AtomicI64::new(0),
            connection: Mutex::new(connection),
        })
    }
    pub async fn close(self) -> Result<(), AccountStoreError> {
        self.readers.close().await;
        self.connection.into_inner().close().await?;
        Ok(())
    }
}

#[cfg(unix)]
fn secure_file(path: &Path) -> std::io::Result<()> {
    use rustix::fs::{Mode, OFlags, open};
    use std::{
        fs::{File, Permissions},
        io::ErrorKind,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    let file = File::from(open(
        path,
        OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    file.set_permissions(Permissions::from_mode(0o600))?;
    if file.metadata()?.mode() & 0o7777 != 0o600 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
