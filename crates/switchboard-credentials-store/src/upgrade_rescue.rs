//! Top-level legacy upgrade rescue entrypoints invoked by `machine_local.sqlite`
//! and `provider-operations.sqlite` before dropping legacy secret storage.

use std::path::Path;

use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, CredentialsStoreError,
    legacy_migration::{
        insert_or_verify_legacy_machine_identity, insert_or_verify_legacy_provider_secrets,
        read_legacy_machine_identity, read_legacy_provider_secrets,
    },
};

/// Rescues a legacy `machine_identity` row from `legacy_machine_local_db` into
/// sibling `credentials.sqlite` (creating `credentials.sqlite` with mode `0600`
/// only when a legacy row actually exists). Fails closed on corruption or conflict.
pub async fn rescue_legacy_machine_identity_from_path(
    legacy_machine_local_db: &Path,
) -> Result<bool, CredentialsStoreError> {
    let Some(directory) = legacy_machine_local_db.parent() else {
        return Ok(false);
    };
    let Some(row) = read_legacy_machine_identity(legacy_machine_local_db)
        .await
        .map_err(CredentialsStoreError::from_legacy_error)?
    else {
        return Ok(false);
    };
    let mut store = CredentialsStore::open(&directory.join(CREDENTIALS_DATABASE)).await?;
    let imported = insert_or_verify_legacy_machine_identity(store.connection_mut().await?, row)
        .await
        .map_err(CredentialsStoreError::from_legacy_error);
    let closed = store.close().await;
    let imported = imported?;
    closed?;
    Ok(imported)
}

/// Rescues any legacy `central_secret_sealed` rows from `provider-operations.sqlite`
/// into sibling `credentials.sqlite` (`session_credentials`) before the column is dropped.
/// Fails closed on any malformed row, write failure, or conflicting destination row.
pub async fn rescue_legacy_provider_secrets_from_path(
    legacy_provider_db: &Path,
) -> Result<usize, CredentialsStoreError> {
    let Some(directory) = legacy_provider_db.parent() else {
        return Ok(0);
    };
    let rows = read_legacy_provider_secrets(legacy_provider_db)
        .await
        .map_err(CredentialsStoreError::from_legacy_error)?;
    if rows.is_empty() {
        return Ok(0);
    }
    let mut store = CredentialsStore::open(&directory.join(CREDENTIALS_DATABASE)).await?;
    let migrated = insert_or_verify_legacy_provider_secrets(store.connection_mut().await?, &rows)
        .await
        .map_err(CredentialsStoreError::from_legacy_error);
    let closed = store.close().await;
    let migrated = migrated?;
    closed?;
    Ok(migrated)
}
