//! One-time lossless rescue of legacy secrets from `machine_local.sqlite` and
//! `provider-operations.sqlite` into `credentials.sqlite`.

use std::{fs, io, path::Path};

use serde::Deserialize;
use sqlite_storage_maintenance::TransactionStart;
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, CredentialsStoreError, SessionCredentialWrite,
    StoredCredentialHarness,
};

#[derive(Deserialize)]
struct LegacyAttachment {
    machine_id: MachineId,
    organization_id: String,
    enrollment_id: String,
    workspace_id: WorkspaceId,
}

/// Rescues a legacy `machine_identity` row from `legacy_machine_local_db` into
/// sibling `credentials.sqlite` (creating `credentials.sqlite` with mode `0600`
/// only when a legacy row actually exists).
pub async fn rescue_legacy_machine_identity_from_path(
    legacy_machine_local_db: &Path,
) -> Result<bool, CredentialsStoreError> {
    let Some(directory) = legacy_machine_local_db.parent() else {
        return Ok(false);
    };
    let Some(row) = read_legacy_machine_identity(legacy_machine_local_db).await? else {
        return Ok(false);
    };
    let mut store = CredentialsStore::open(&directory.join(CREDENTIALS_DATABASE)).await?;
    let imported = insert_legacy_machine_identity(&mut store, row).await;
    let closed = store.close().await;
    let imported = imported?;
    closed?;
    Ok(imported)
}

pub(crate) async fn rescue_legacy_machine_identity_into_store(
    store: &mut CredentialsStore,
    legacy_machine_local_db: &Path,
) -> Result<bool, CredentialsStoreError> {
    let existing: Option<i64> =
        sqlx::query_scalar!("SELECT 1 AS found FROM machine_identity LIMIT 1")
            .fetch_optional(&mut store.connection)
            .await?;
    if existing.is_some() {
        return Ok(false);
    }
    let Some(row) = read_legacy_machine_identity(legacy_machine_local_db).await? else {
        return Ok(false);
    };
    insert_legacy_machine_identity(store, row).await
}

struct LegacyMachineIdentityRow {
    machine_id: String,
    enrollment_generation: i64,
    enrollment_json: Option<String>,
    enrollment_sealed: Option<Vec<u8>>,
    created_at: i64,
    updated_at: i64,
}

async fn read_legacy_machine_identity(
    legacy_db: &Path,
) -> Result<Option<LegacyMachineIdentityRow>, CredentialsStoreError> {
    let Some(options) = read_only_if_regular(legacy_db)? else {
        return Ok(None);
    };
    let mut connection = SqliteConnection::connect_with(&options).await?;
    let has_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'machine_identity' LIMIT 1",
    )
    .fetch_optional(&mut connection)
    .await?;
    if has_table.is_none() {
        connection.close().await?;
        return Ok(None);
    }
    let has_enrollment_cols: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('machine_identity')
         WHERE name IN ('enrollment_generation', 'enrollment_json', 'enrollment_sealed')",
    )
    .fetch_one(&mut connection)
    .await?;
    let row = if has_enrollment_cols == 3 {
        sqlx::query(
            "SELECT machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
             FROM machine_identity LIMIT 1",
        )
        .fetch_optional(&mut connection)
        .await?
        .map(|row| -> Result<LegacyMachineIdentityRow, sqlx::Error> {
            Ok(LegacyMachineIdentityRow {
                machine_id: row.try_get("machine_id")?,
                enrollment_generation: row.try_get("enrollment_generation")?,
                enrollment_json: row.try_get("enrollment_json")?,
                enrollment_sealed: row.try_get("enrollment_sealed")?,
                created_at: row.try_get("created_at")?,
                updated_at: row.try_get("updated_at")?,
            })
        })
        .transpose()?
    } else {
        sqlx::query("SELECT machine_id, created_at, updated_at FROM machine_identity LIMIT 1")
            .fetch_optional(&mut connection)
            .await?
            .map(|row| -> Result<LegacyMachineIdentityRow, sqlx::Error> {
                Ok(LegacyMachineIdentityRow {
                    machine_id: row.try_get("machine_id")?,
                    enrollment_generation: 0,
                    enrollment_json: None,
                    enrollment_sealed: None,
                    created_at: row.try_get("created_at")?,
                    updated_at: row.try_get("updated_at")?,
                })
            })
            .transpose()?
    };
    connection.close().await?;
    Ok(row)
}

async fn insert_legacy_machine_identity(
    store: &mut CredentialsStore,
    row: LegacyMachineIdentityRow,
) -> Result<bool, CredentialsStoreError> {
    let mut transaction = store.transaction(TransactionStart::Immediate).await?;
    let existing: Option<i64> =
        sqlx::query_scalar!("SELECT 1 AS found FROM machine_identity LIMIT 1")
            .fetch_optional(&mut *transaction)
            .await?;
    if existing.is_some() {
        transaction.rollback().await?;
        return Ok(false);
    }
    sqlx::query!(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?)",
        row.machine_id,
        row.enrollment_generation,
        row.enrollment_json,
        row.enrollment_sealed,
        row.created_at,
        row.updated_at,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(true)
}

/// Rescues any legacy `central_secret_sealed` rows from `provider-operations.sqlite`
/// into sibling `credentials.sqlite` (`session_credentials`) before the column is dropped.
pub async fn rescue_legacy_provider_secrets_from_path(
    legacy_provider_db: &Path,
) -> Result<usize, CredentialsStoreError> {
    let Some(directory) = legacy_provider_db.parent() else {
        return Ok(0);
    };
    let Some(options) = read_only_if_regular(legacy_provider_db)? else {
        return Ok(0);
    };
    let mut connection = SqliteConnection::connect_with(&options).await?;
    let has_column: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('provider_session_records')
         WHERE name = 'central_secret_sealed'",
    )
    .fetch_one(&mut connection)
    .await?;
    if has_column == 0 {
        connection.close().await?;
        return Ok(0);
    }
    let rows = sqlx::query(
        "SELECT target_service_id, target_endpoint_id, target_session_id,
                registration_attachment_json, central_session_id, central_secret_sealed, updated_at_ms
         FROM provider_session_records
         WHERE registration_phase = 'registered'
           AND central_session_id IS NOT NULL
           AND central_secret_sealed IS NOT NULL",
    )
    .fetch_all(&mut connection)
    .await?;
    connection.close().await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let mut store = CredentialsStore::open(&directory.join(CREDENTIALS_DATABASE)).await?;
    let mut migrated = 0usize;
    for row in rows {
        let service_id: String = row.try_get("target_service_id")?;
        let endpoint_id: String = row.try_get("target_endpoint_id")?;
        let target_session_id: String = row.try_get("target_session_id")?;
        let attachment_json: Option<String> = row.try_get("registration_attachment_json")?;
        let central_session_id: String = row.try_get("central_session_id")?;
        let secret_sealed: Vec<u8> = row.try_get("central_secret_sealed")?;
        let updated_at_ms: i64 = row.try_get("updated_at_ms")?;

        let Some(attachment_json) = attachment_json else {
            continue;
        };
        let Ok(attachment) = serde_json::from_str::<LegacyAttachment>(&attachment_json) else {
            continue;
        };
        let Some(harness) = harness_from_endpoint_id(&endpoint_id) else {
            continue;
        };
        let Ok(central_id) = CentralSessionId::try_from(central_session_id) else {
            continue;
        };
        let Ok(agent_session_id) = SessionId::try_from(target_session_id) else {
            continue;
        };
        let Ok(write) = SessionCredentialWrite::new(
            central_id,
            attachment.machine_id,
            attachment.organization_id,
            attachment.enrollment_id,
            attachment.workspace_id,
            harness,
            service_id,
            endpoint_id,
            agent_session_id,
            secret_sealed,
        ) else {
            continue;
        };
        if store
            .insert_session_credential_if_absent(&write, updated_at_ms.max(0))
            .await
            .is_ok_and(|inserted| inserted)
        {
            migrated += 1;
        }
    }
    store.close().await?;
    Ok(migrated)
}

fn harness_from_endpoint_id(endpoint_id: &str) -> Option<StoredCredentialHarness> {
    match endpoint_id {
        "claude-local" => Some(StoredCredentialHarness::Claude),
        "cursor-local" => Some(StoredCredentialHarness::Cursor),
        "antigravity-local" => Some(StoredCredentialHarness::Antigravity),
        "codex-local" => Some(StoredCredentialHarness::Codex),
        _ => None,
    }
}

fn read_only_if_regular(
    database: &Path,
) -> Result<Option<SqliteConnectOptions>, CredentialsStoreError> {
    match fs::symlink_metadata(database) {
        Ok(metadata) if metadata.is_file() => Ok(Some(
            SqliteConnectOptions::new()
                .filename(database)
                .create_if_missing(false)
                .read_only(true),
        )),
        Ok(_) => Err(CredentialsStoreError::InvalidDatabasePath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CredentialsStoreError::Filesystem(error)),
    }
}
