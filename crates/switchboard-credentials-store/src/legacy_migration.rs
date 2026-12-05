//! One-time fail-closed rescue of legacy secrets from `machine_local.sqlite` and
//! `provider-operations.sqlite` into `credentials.sqlite`.
//!
//! Operates directly on `&mut SqliteConnection` so the module graph remains a
//! strict DAG with zero cycles.

use std::{io, path::Path};

use serde::Deserialize;
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

use crate::{
    SessionCredentialWrite, StoredCredentialHarness, StoredEnrollmentRow, StoredSessionCredential,
    private_file_guard::{
        PrivateFileError, confirm_read_identity, verify_existing_database_for_read,
    },
};

#[derive(Debug)]
pub(crate) enum LegacyRescueError {
    InvalidPath,
    Io(io::Error),
    Database(sqlx::Error),
    Corrupt(String),
    Conflict(String),
}

impl From<PrivateFileError> for LegacyRescueError {
    fn from(error: PrivateFileError) -> Self {
        match error {
            PrivateFileError::InvalidPath => Self::InvalidPath,
            PrivateFileError::Io(source) => Self::Io(source),
        }
    }
}

impl From<sqlx::Error> for LegacyRescueError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Deserialize)]
struct LegacyAttachment {
    machine_id: MachineId,
    organization_id: String,
    enrollment_id: String,
    workspace_id: WorkspaceId,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct LegacyMachineIdentityRow {
    pub(crate) machine_id: String,
    pub(crate) enrollment_generation: i64,
    pub(crate) enrollment_json: Option<String>,
    pub(crate) enrollment_sealed: Option<Vec<u8>>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

pub(crate) async fn read_legacy_machine_identity(
    legacy_db: &Path,
) -> Result<Option<LegacyMachineIdentityRow>, LegacyRescueError> {
    let Some((options, expected_identity)) = open_legacy_read_only(legacy_db)? else {
        return Ok(None);
    };
    let mut connection = SqliteConnection::connect_with(&options).await?;
    if let Err(error) = confirm_read_identity(legacy_db, expected_identity) {
        let _ = connection.close().await;
        return Err(error.into());
    }
    let result = read_legacy_machine_identity_snapshot(&mut connection).await;
    let closed = connection.close().await;
    let row = result?;
    closed?;
    Ok(row)
}

async fn read_legacy_machine_identity_snapshot(
    connection: &mut SqliteConnection,
) -> Result<Option<LegacyMachineIdentityRow>, LegacyRescueError> {
    let mut snapshot = connection.begin().await?;
    let has_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'machine_identity' LIMIT 1",
    )
    .fetch_optional(&mut *snapshot)
    .await?;
    if has_table.is_none() {
        snapshot.rollback().await?;
        return Ok(None);
    }
    let has_enrollment_cols: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('machine_identity')
         WHERE name IN ('enrollment_generation', 'enrollment_json', 'enrollment_sealed')",
    )
    .fetch_one(&mut *snapshot)
    .await?;
    if has_enrollment_cols != 0 && has_enrollment_cols != 3 {
        snapshot.rollback().await?;
        return Err(LegacyRescueError::Corrupt(format!(
            "legacy machine_identity has partial enrollment schema ({has_enrollment_cols} of 3 columns)"
        )));
    }
    let rows = if has_enrollment_cols == 3 {
        sqlx::query(
            "SELECT machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
             FROM machine_identity LIMIT 2",
        )
        .fetch_all(&mut *snapshot)
        .await?
        .into_iter()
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
        .collect::<Result<Vec<_>, _>>()?
    } else {
        sqlx::query("SELECT machine_id, created_at, updated_at FROM machine_identity LIMIT 2")
            .fetch_all(&mut *snapshot)
            .await?
            .into_iter()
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
            .collect::<Result<Vec<_>, _>>()?
    };
    snapshot.rollback().await?;
    if rows.len() > 1 {
        return Err(LegacyRescueError::Corrupt(
            "legacy machine_identity contains multiple rows".to_owned(),
        ));
    }
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    validate_legacy_machine_row(&row)?;
    Ok(Some(row))
}

fn validate_legacy_machine_row(row: &LegacyMachineIdentityRow) -> Result<(), LegacyRescueError> {
    row.machine_id
        .parse::<MachineId>()
        .map_err(|_| LegacyRescueError::Corrupt("invalid legacy machine_id".to_owned()))?;
    if row.created_at < 0 || row.updated_at < 0 {
        return Err(LegacyRescueError::Corrupt(
            "negative legacy machine_identity timestamp".to_owned(),
        ));
    }
    StoredEnrollmentRow::from_columns(
        row.enrollment_generation,
        row.enrollment_json.as_deref().map(str::as_bytes),
        row.enrollment_sealed.clone(),
    )
    .map_err(|error| LegacyRescueError::Corrupt(format!("corrupt legacy enrollment: {error}")))?;
    Ok(())
}

pub(crate) async fn rescue_legacy_machine_identity_into_connection(
    destination: &mut SqliteConnection,
    legacy_machine_local_db: &Path,
) -> Result<bool, LegacyRescueError> {
    let Some(row) = read_legacy_machine_identity(legacy_machine_local_db).await? else {
        return Ok(false);
    };
    insert_or_verify_legacy_machine_identity(destination, row).await
}

pub(crate) async fn insert_or_verify_legacy_machine_identity(
    destination: &mut SqliteConnection,
    row: LegacyMachineIdentityRow,
) -> Result<bool, LegacyRescueError> {
    let mut transaction = destination.begin_with("BEGIN IMMEDIATE").await?;
    let existing = sqlx::query!(
        "SELECT machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         FROM machine_identity LIMIT 2"
    )
    .fetch_all(&mut *transaction)
    .await?;
    if existing.len() > 1 {
        transaction.rollback().await?;
        return Err(LegacyRescueError::Conflict(
            "destination credentials.sqlite contains multiple machine_identity rows".to_owned(),
        ));
    }
    if let Some(current) = existing.into_iter().next() {
        let already_ahead = current.machine_id == row.machine_id
            && current.enrollment_generation > row.enrollment_generation;
        let matches = current.machine_id == row.machine_id
            && current.enrollment_generation == row.enrollment_generation
            && current.enrollment_json == row.enrollment_json
            && current.enrollment_sealed == row.enrollment_sealed
            && current.created_at == row.created_at
            && current.updated_at == row.updated_at;
        transaction.rollback().await?;
        if matches || already_ahead {
            return Ok(false);
        }
        return Err(LegacyRescueError::Conflict(
            "destination credentials.sqlite already holds a different machine_identity row"
                .to_owned(),
        ));
    }
    sqlx::query!(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?)",
        row.machine_id,
        row.enrollment_generation,
        row.enrollment_json,
        row.enrollment_sealed.clone(),
        row.created_at,
        row.updated_at,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(true)
}

pub(crate) async fn read_legacy_provider_secrets(
    legacy_provider_db: &Path,
) -> Result<Vec<(SessionCredentialWrite, i64)>, LegacyRescueError> {
    let Some((options, expected_identity)) = open_legacy_read_only(legacy_provider_db)? else {
        return Ok(Vec::new());
    };
    let mut connection = SqliteConnection::connect_with(&options).await?;
    if let Err(error) = confirm_read_identity(legacy_provider_db, expected_identity) {
        let _ = connection.close().await;
        return Err(error.into());
    }
    let result = read_legacy_provider_secrets_snapshot(&mut connection).await;
    let closed = connection.close().await;
    let rows = result?;
    closed?;
    Ok(rows)
}

async fn read_legacy_provider_secrets_snapshot(
    connection: &mut SqliteConnection,
) -> Result<Vec<(SessionCredentialWrite, i64)>, LegacyRescueError> {
    let mut snapshot = connection.begin().await?;
    let has_column: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('provider_session_records')
         WHERE name = 'central_secret_sealed'",
    )
    .fetch_one(&mut *snapshot)
    .await?;
    if has_column == 0 {
        snapshot.rollback().await?;
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT target_service_id, target_endpoint_id, target_session_id,
                registration_phase, registration_attachment_json, central_session_id,
                central_secret_sealed, updated_at_ms
         FROM provider_session_records
         WHERE central_secret_sealed IS NOT NULL",
    )
    .fetch_all(&mut *snapshot)
    .await?;
    snapshot.rollback().await?;

    let mut validated = Vec::with_capacity(rows.len());
    for row in rows {
        let service_id: String = row.try_get("target_service_id")?;
        let endpoint_id: String = row.try_get("target_endpoint_id")?;
        let target_session_id: String = row.try_get("target_session_id")?;
        let phase: Option<String> = row.try_get("registration_phase")?;
        let attachment_json: Option<String> = row.try_get("registration_attachment_json")?;
        let central_session_id: Option<String> = row.try_get("central_session_id")?;
        let secret_sealed: Vec<u8> = row.try_get("central_secret_sealed")?;
        let updated_at_ms: i64 = row.try_get("updated_at_ms")?;

        if phase.as_deref() != Some("registered") {
            return Err(LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} has non-registered phase {phase:?}"
            )));
        }
        let attachment_json = attachment_json.ok_or_else(|| {
            LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} is missing registration_attachment_json"
            ))
        })?;
        let attachment: LegacyAttachment =
            serde_json::from_str(&attachment_json).map_err(|_| {
                LegacyRescueError::Corrupt(format!(
                    "legacy secret row for {target_session_id} has corrupt registration_attachment_json"
                ))
            })?;
        let harness = harness_from_endpoint_id(&endpoint_id).ok_or_else(|| {
            LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} has unknown endpoint {endpoint_id}"
            ))
        })?;
        let central_id_raw = central_session_id.ok_or_else(|| {
            LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} is missing central_session_id"
            ))
        })?;
        let central_id = CentralSessionId::try_from(central_id_raw).map_err(|_| {
            LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} has invalid central_session_id"
            ))
        })?;
        let agent_session_id = SessionId::try_from(target_session_id.clone()).map_err(|_| {
            LegacyRescueError::Corrupt(format!(
                "legacy secret row has invalid agent_session_id {target_session_id}"
            ))
        })?;
        if updated_at_ms < 0 {
            return Err(LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} has negative updated_at_ms"
            )));
        }
        let write = SessionCredentialWrite::new(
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
        )
        .map_err(|_| {
            LegacyRescueError::Corrupt(format!(
                "legacy secret row for {target_session_id} failed domain validation"
            ))
        })?;
        validated.push((write, updated_at_ms));
    }
    Ok(validated)
}

pub(crate) async fn insert_or_verify_legacy_provider_secrets(
    destination: &mut SqliteConnection,
    rows: &[(SessionCredentialWrite, i64)],
) -> Result<usize, LegacyRescueError> {
    let mut transaction = destination.begin_with("BEGIN IMMEDIATE").await?;
    let mut inserted_count = 0usize;
    for (write, now_ms) in rows {
        let central_id = write.central_session_id().as_str();
        let agent_session_id = write.agent_session_id().as_str();
        let collision: Option<i64> = sqlx::query_scalar!(
            "SELECT 1 AS found FROM session_credentials
             WHERE agent_session_id = ? AND central_session_id != ?
             LIMIT 1",
            agent_session_id,
            central_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if collision.is_some() {
            transaction.rollback().await?;
            return Err(LegacyRescueError::Conflict(format!(
                "destination session_credentials already maps agent_session_id {agent_session_id} to another central_session_id"
            )));
        }
        let existing = sqlx::query!(
            "SELECT central_session_id, machine_id, organization_id, enrollment_id,
                    workspace_id, agent_program, endpoint_service_id, endpoint_id,
                    agent_session_id, secret_sealed, attachment_generation, secret_generation,
                    created_at, updated_at
             FROM session_credentials
             WHERE central_session_id = ?",
            central_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some(current) = existing {
            let stored = StoredSessionCredential::from_columns(
                current.central_session_id,
                current.machine_id,
                current.organization_id,
                current.enrollment_id,
                current.workspace_id,
                current.agent_program,
                current.endpoint_service_id,
                current.endpoint_id,
                current.agent_session_id,
                current.secret_sealed,
                current.attachment_generation,
                current.secret_generation,
                current.created_at,
                current.updated_at,
            )
            .map_err(|_| {
                LegacyRescueError::Conflict(format!("destination row for {central_id} is corrupt"))
            })?;
            let already_ahead = write.matches_attachment_identity(&stored)
                && (stored.attachment_generation > write.attachment_generation()
                    || (stored.attachment_generation == write.attachment_generation()
                        && stored.secret_generation > 1));
            if !write.matches_stored_record(&stored) && !already_ahead {
                transaction.rollback().await?;
                return Err(LegacyRescueError::Conflict(format!(
                    "destination credentials.sqlite holds a different credential for {central_id}"
                )));
            }
            continue;
        }
        let machine_id = write.machine_id().as_str();
        let org_id = write.organization_id();
        let enrollment_id = write.enrollment_id();
        let workspace_id = write.workspace_id().as_str();
        let program = write.agent_program().as_str();
        let service_id = write.endpoint_service_id();
        let endpoint_id = write.endpoint_id();
        let secret = write.sealed_secret();
        let attachment_generation = write.attachment_generation();
        sqlx::query!(
            "INSERT INTO session_credentials (
                central_session_id, machine_id, organization_id, enrollment_id,
                workspace_id, agent_program, endpoint_service_id, endpoint_id,
                agent_session_id, secret_sealed, attachment_generation, secret_generation,
                created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
            central_id,
            machine_id,
            org_id,
            enrollment_id,
            workspace_id,
            program,
            service_id,
            endpoint_id,
            agent_session_id,
            secret,
            attachment_generation,
            now_ms,
            now_ms,
        )
        .execute(&mut *transaction)
        .await?;
        inserted_count += 1;
    }
    transaction.commit().await?;
    Ok(inserted_count)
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

fn open_legacy_read_only(
    database: &Path,
) -> Result<
    Option<(
        SqliteConnectOptions,
        crate::private_file_guard::FileIdentity,
    )>,
    LegacyRescueError,
> {
    let Some(identity) = verify_existing_database_for_read(database)? else {
        return Ok(None);
    };
    Ok(Some((
        SqliteConnectOptions::new()
            .filename(database)
            .create_if_missing(false)
            .read_only(true),
        identity,
    )))
}
