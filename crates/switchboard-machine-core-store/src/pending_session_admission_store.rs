//! Durable work for retrying a session admission. These rows never confer access.

use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};
use sqlite_storage_maintenance::TransactionStart;
use uuid::{NoContext, Timestamp, Uuid, Variant};
use workspace_ids::{MachineId, SessionApprovalId, SessionId, WorkspaceId};

use crate::{MachineLocalStore, MachineLocalStoreError};

pub use switchboard_credentials_store::StoredCredentialHarness as StoredInteractiveHarness;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewPendingSessionAdmission {
    pub approval_id: SessionApprovalId,
    pub agent_session_id: SessionId,
    pub endpoint_service_id: String,
    pub endpoint_id: String,
    pub harness: StoredInteractiveHarness,
    pub workspace_id: WorkspaceId,
    pub machine_id: MachineId,
    pub enrollment_id: String,
    pub organization_id: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingSessionAdmissionRow {
    pub pending_admission_id: Uuid,
    pub approval_id: SessionApprovalId,
    pub agent_session_id: SessionId,
    pub endpoint_service_id: String,
    pub endpoint_id: String,
    pub harness: StoredInteractiveHarness,
    pub workspace_id: WorkspaceId,
    pub machine_id: MachineId,
    pub enrollment_id: String,
    pub organization_id: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum PendingSessionAdmissionError {
    #[error("pending session admission storage unavailable")]
    Storage(#[from] sqlx::Error),
    #[error("invalid pending session admission field {0}")]
    Invalid(&'static str),
    #[error("invalid stored pending session admission field {0}")]
    Corrupt(&'static str),
}

pub struct PendingSessionAdmissionStore(MachineLocalStore);

impl PendingSessionAdmissionStore {
    pub async fn open(path: &Path) -> Result<Self, MachineLocalStoreError> {
        MachineLocalStore::open(path).await.map(Self)
    }

    pub async fn close(self) -> Result<(), MachineLocalStoreError> {
        self.0.close().await
    }

    /// Repeat writes for an approval retain its creation time. A new approval for
    /// the same session and endpoint replaces the old pending work atomically.
    pub async fn upsert(
        &mut self,
        write: &NewPendingSessionAdmission,
        now: DateTime<Utc>,
    ) -> Result<(), PendingSessionAdmissionError> {
        validate_endpoint(&write.endpoint_service_id, &write.endpoint_id)
            .map_err(PendingSessionAdmissionError::Invalid)?;
        validate_uuidv7(&write.enrollment_id)
            .ok_or(PendingSessionAdmissionError::Invalid("enrollment_id"))?;
        validate_uuidv7(&write.organization_id)
            .ok_or(PendingSessionAdmissionError::Invalid("organization_id"))?;
        let expires_at = encode_timestamp(write.expires_at, "expires_at")?;
        let at = encode_timestamp(now, "created_at")?;
        let id = Uuid::new_v7(Timestamp::from_unix(
            NoContext,
            now.timestamp().max(0).unsigned_abs(),
            now.timestamp_subsec_nanos(),
        ))
        .to_string();
        let approval_id = write.approval_id.as_str();
        let agent_session_id = write.agent_session_id.as_str();
        let endpoint_service_id = write.endpoint_service_id.as_str();
        let endpoint_id = write.endpoint_id.as_str();
        let harness = write.harness.as_str();
        let workspace_id = write.workspace_id.as_str();
        let machine_id = write.machine_id.as_str();
        let enrollment_id = write.enrollment_id.as_str();
        let organization_id = write.organization_id.as_str();

        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        sqlx::query!(
            "DELETE FROM pending_session_admissions
             WHERE agent_session_id = ?1 AND endpoint_service_id = ?2 AND endpoint_id = ?3
               AND approval_id <> ?4",
            agent_session_id,
            endpoint_service_id,
            endpoint_id,
            approval_id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "INSERT INTO pending_session_admissions (
                 pending_admission_id, approval_id, agent_session_id, endpoint_service_id,
                 endpoint_id, harness, workspace_id, machine_id, enrollment_id,
                 organization_id, expires_at, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)
             ON CONFLICT(approval_id) DO UPDATE SET
                 agent_session_id = excluded.agent_session_id,
                 endpoint_service_id = excluded.endpoint_service_id,
                 endpoint_id = excluded.endpoint_id,
                 harness = excluded.harness,
                 workspace_id = excluded.workspace_id,
                 machine_id = excluded.machine_id,
                 enrollment_id = excluded.enrollment_id,
                 organization_id = excluded.organization_id,
                 expires_at = excluded.expires_at,
                 updated_at = max(pending_session_admissions.updated_at, excluded.updated_at)",
            id,
            approval_id,
            agent_session_id,
            endpoint_service_id,
            endpoint_id,
            harness,
            workspace_id,
            machine_id,
            enrollment_id,
            organization_id,
            expires_at,
            at
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list(
        &mut self,
    ) -> Result<Vec<PendingSessionAdmissionRow>, PendingSessionAdmissionError> {
        read_pending_admissions(self.0.connection_mut().await?).await
    }

    pub async fn delete_by_approval_id(
        &mut self,
        approval_id: &SessionApprovalId,
    ) -> Result<bool, PendingSessionAdmissionError> {
        let approval_id = approval_id.as_str();
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let changed = sqlx::query!(
            "DELETE FROM pending_session_admissions WHERE approval_id = ?",
            approval_id
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(changed != 0)
    }

    pub async fn delete_by_session(
        &mut self,
        agent_session_id: &SessionId,
        endpoint_service_id: &str,
        endpoint_id: &str,
    ) -> Result<bool, PendingSessionAdmissionError> {
        validate_endpoint(endpoint_service_id, endpoint_id)
            .map_err(PendingSessionAdmissionError::Invalid)?;
        let agent_session_id = agent_session_id.as_str();
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let changed = sqlx::query!(
            "DELETE FROM pending_session_admissions
             WHERE agent_session_id = ?1 AND endpoint_service_id = ?2 AND endpoint_id = ?3",
            agent_session_id,
            endpoint_service_id,
            endpoint_id
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(changed != 0)
    }

    pub async fn prune_expired(
        &mut self,
        now: DateTime<Utc>,
    ) -> Result<u64, PendingSessionAdmissionError> {
        let cutoff = encode_timestamp(now, "expires_at")?;
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        // Validate the canonical timestamps before using their text order for expiry.
        read_pending_admissions(&mut tx).await?;
        let changed = sqlx::query!(
            "DELETE FROM pending_session_admissions WHERE expires_at <= ?",
            cutoff
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(changed)
    }
}

struct StoredPendingAdmission {
    pending_admission_id: String,
    approval_id: String,
    agent_session_id: String,
    endpoint_service_id: String,
    endpoint_id: String,
    harness: String,
    workspace_id: String,
    machine_id: String,
    enrollment_id: String,
    organization_id: String,
    expires_at: String,
    created_at: String,
    updated_at: String,
}

impl StoredPendingAdmission {
    fn decode(self) -> Result<PendingSessionAdmissionRow, PendingSessionAdmissionError> {
        use PendingSessionAdmissionError::Corrupt;

        let pending_admission_id =
            validate_uuidv7(&self.pending_admission_id).ok_or(Corrupt("pending_admission_id"))?;
        let created_at = decode_timestamp(&self.created_at).ok_or(Corrupt("created_at"))?;
        let updated_at = decode_timestamp(&self.updated_at)
            .filter(|updated_at| *updated_at >= created_at)
            .ok_or(Corrupt("updated_at"))?;
        let expires_at = decode_timestamp(&self.expires_at).ok_or(Corrupt("expires_at"))?;
        validate_endpoint(&self.endpoint_service_id, &self.endpoint_id).map_err(Corrupt)?;
        validate_uuidv7(&self.enrollment_id).ok_or(Corrupt("enrollment_id"))?;
        validate_uuidv7(&self.organization_id).ok_or(Corrupt("organization_id"))?;
        Ok(PendingSessionAdmissionRow {
            pending_admission_id,
            approval_id: self
                .approval_id
                .try_into()
                .map_err(|_| Corrupt("approval_id"))?,
            agent_session_id: self
                .agent_session_id
                .try_into()
                .map_err(|_| Corrupt("agent_session_id"))?,
            endpoint_service_id: self.endpoint_service_id,
            endpoint_id: self.endpoint_id,
            harness: StoredInteractiveHarness::parse(&self.harness)
                .map_err(|_| Corrupt("harness"))?,
            workspace_id: self
                .workspace_id
                .try_into()
                .map_err(|_| Corrupt("workspace_id"))?,
            machine_id: self
                .machine_id
                .try_into()
                .map_err(|_| Corrupt("machine_id"))?,
            enrollment_id: self.enrollment_id,
            organization_id: self.organization_id,
            expires_at,
            created_at,
            updated_at,
        })
    }
}

async fn read_pending_admissions(
    connection: &mut sqlx::SqliteConnection,
) -> Result<Vec<PendingSessionAdmissionRow>, PendingSessionAdmissionError> {
    // A wildcard type override makes SQLx reject a BLOB even if it contains valid UTF-8.
    sqlx::query_as!(
        StoredPendingAdmission,
        r#"SELECT pending_admission_id AS "pending_admission_id!: _", approval_id AS "approval_id!: _",
                  agent_session_id AS "agent_session_id!: _", endpoint_service_id AS "endpoint_service_id!: _",
                  endpoint_id AS "endpoint_id!: _", harness AS "harness!: _",
                  workspace_id AS "workspace_id!: _", machine_id AS "machine_id!: _",
                  enrollment_id AS "enrollment_id!: _", organization_id AS "organization_id!: _",
                  expires_at AS "expires_at!: _", created_at AS "created_at!: _", updated_at AS "updated_at!: _"
           FROM pending_session_admissions ORDER BY created_at ASC, pending_admission_id ASC"#
    )
    .fetch_all(connection)
    .await
    .map_err(read_error)?
    .into_iter()
    .map(StoredPendingAdmission::decode)
    .collect()
}

fn read_error(error: sqlx::Error) -> PendingSessionAdmissionError {
    // The checked query reports column decode errors by result position.
    const FIELDS: [&str; 13] = [
        "pending_admission_id",
        "approval_id",
        "agent_session_id",
        "endpoint_service_id",
        "endpoint_id",
        "harness",
        "workspace_id",
        "machine_id",
        "enrollment_id",
        "organization_id",
        "expires_at",
        "created_at",
        "updated_at",
    ];
    if let sqlx::Error::ColumnDecode { index, .. } = &error
        && let Some(field) = index
            .parse::<usize>()
            .ok()
            .and_then(|index| FIELDS.get(index))
    {
        return PendingSessionAdmissionError::Corrupt(field);
    }
    PendingSessionAdmissionError::Storage(error)
}

fn validate_endpoint(service_id: &str, endpoint_id: &str) -> Result<(), &'static str> {
    if service_id.is_empty()
        || service_id
            .chars()
            .any(|character| character == '\0' || character.is_whitespace())
    {
        return Err("endpoint_service_id");
    }
    if !(1..=64).contains(&endpoint_id.len())
        || !endpoint_id
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase)
        || !endpoint_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("endpoint_id");
    }
    Ok(())
}

fn validate_uuidv7(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value).ok().filter(|id| {
        id.get_version_num() == 7 && id.get_variant() == Variant::RFC4122 && id.to_string() == value
    })
}

fn decode_timestamp(value: &str) -> Option<DateTime<Utc>> {
    // Equal-width UTC timestamps sort chronologically in SQLite.
    if value.len() != 30 {
        return None;
    }
    value
        .parse::<DateTime<Utc>>()
        .ok()
        .filter(|parsed| parsed.to_rfc3339_opts(SecondsFormat::Nanos, true) == value)
}

fn encode_timestamp(
    timestamp: DateTime<Utc>,
    field: &'static str,
) -> Result<String, PendingSessionAdmissionError> {
    let value = timestamp.to_rfc3339_opts(SecondsFormat::Nanos, true);
    if decode_timestamp(&value) == Some(timestamp) {
        Ok(value)
    } else {
        Err(PendingSessionAdmissionError::Invalid(field))
    }
}
