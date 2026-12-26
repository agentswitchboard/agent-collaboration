//! Errors shared by the provider operation and session persistence boundaries.

use sqlx::migrate::MigrateError;
use switchboard_session_store_contracts::SessionStoreError;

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
    #[error("the session is awaiting local settlement of its Central ending")]
    SettlementPending,
}

impl From<ProviderOperationStoreError> for SessionStoreError {
    fn from(error: ProviderOperationStoreError) -> Self {
        match error {
            ProviderOperationStoreError::Database(error) => {
                tracing::error!(%error, "session store database operation failed");
                Self::CommitOutcomeUnknown
            }
            ProviderOperationStoreError::InvalidIdentity => Self::InvalidIdentity,
            ProviderOperationStoreError::InvalidRecord => Self::InvalidRecord,
            ProviderOperationStoreError::NotFound => Self::NotFound,
            ProviderOperationStoreError::TransitionConflict => Self::TransitionConflict,
            ProviderOperationStoreError::SessionIdCollision => Self::SessionIdCollision,
            ProviderOperationStoreError::SettlementPending => Self::SettlementPending,
            ProviderOperationStoreError::Migration(_)
            | ProviderOperationStoreError::StorageMaintenance(_)
            | ProviderOperationStoreError::LegacyCredentialMigration(_) => {
                tracing::error!(%error, "unexpected maintenance error during a session store operation");
                Self::CommitOutcomeUnknown
            }
        }
    }
}

impl From<SessionStoreError> for ProviderOperationStoreError {
    fn from(error: SessionStoreError) -> Self {
        match error {
            SessionStoreError::CommitOutcomeUnknown => {
                Self::Database(sqlx::Error::Protocol(error.to_string()))
            }
            SessionStoreError::InvalidIdentity => Self::InvalidIdentity,
            SessionStoreError::InvalidRecord => Self::InvalidRecord,
            SessionStoreError::NotFound => Self::NotFound,
            SessionStoreError::TransitionConflict => Self::TransitionConflict,
            SessionStoreError::SessionIdCollision => Self::SessionIdCollision,
            SessionStoreError::SettlementPending => Self::SettlementPending,
        }
    }
}
