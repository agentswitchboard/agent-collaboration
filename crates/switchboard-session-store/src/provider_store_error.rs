//! Errors shared by the provider operation and session persistence boundaries.

use sqlx::migrate::MigrateError;

#[derive(Debug, thiserror::Error)]
pub enum ProviderOperationStoreError {
    #[error("provider operation storage unavailable")]
    Database(#[from] sqlx::Error),
    #[error("provider operation migration failed")]
    Migration(#[from] MigrateError),
    #[error("provider operation storage maintenance failed")]
    StorageMaintenance(#[from] sqlite_storage_maintenance::SqliteStorageMaintenanceError),
    #[error("legacy session secret rescue into credentials.sqlite failed")]
    LegacyCredentialMigration(#[from] switchboard_credentials_store::CredentialsStoreError),
    #[error("provider operation identity is invalid")]
    InvalidIdentity,
    #[error("provider operation record is invalid")]
    InvalidRecord,
    #[error("provider operation was not found")]
    NotFound,
    #[error("provider operation state does not permit this transition")]
    TransitionConflict,
    #[error("the agent session id is already recorded on this Mac")]
    SessionIdCollision,
}
