//! Machine-local profile and quota observation storage.
#![deny(clippy::wildcard_enum_match_arm)]
mod profiles;
mod projections;
pub use projections::ProfileProjection;
mod rows;

use sqlite_storage_maintenance::{configure_new_database_options, prepare_existing_database};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::path::Path;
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

/// A local listing can explain omissions without exposing database rows on the wire.
pub struct AccountInventory {
    pub profiles: Vec<switchboard_account_contracts::AccountProfile>,
    pub unreadable_ids: Vec<String>,
}

pub struct AccountStore {
    connection: Mutex<SqliteConnection>,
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
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }
    pub async fn close(self) -> Result<(), AccountStoreError> {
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

#[cfg(test)]
mod prune_test;
