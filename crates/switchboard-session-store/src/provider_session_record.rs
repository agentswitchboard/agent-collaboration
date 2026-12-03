//! Durable provider session metadata needed for load-on-demand and approvals.
use crate::provider_operation_store::OneStatementWrite;
use crate::provider_session_registration::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionEnding, StoredProviderRegistration,
};
use crate::{ProviderOperationStore, ProviderOperationStoreError};
use collaboration_protocol::{
    ConversationBindingIdentity, EndpointRef, OperationId, ProviderIdentity,
    ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage,
    ProviderReconciliationState, ProviderRequestedPolicy, ProviderWorkingDirectory, SessionId,
    SessionRef,
};
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSessionRecord {
    pub target: SessionRef,
    pub working_directory: ProviderWorkingDirectory,
    pub requested_policy: ProviderRequestedPolicy,
    pub created_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub updated_at_ms: i64,
    /// What a resume needs to rebuild the session's setup.
    pub resume: ProviderSessionResumeInputs,
}

/// What a resumed session needs to rebuild the setup it was created with
/// (D1 R18; owner Decision 3, option A): the mode it was asked to start in,
/// the work roots its creator named, and its scratch folder. A session
/// recorded before these were kept has none of them, and a resume keeps the
/// fallback: no Router allowance, every request asks the approver.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderSessionResumeInputs {
    pub requested_mode: Option<String>,
    pub work_roots: Option<Vec<ProviderWorkingDirectory>>,
    pub scratch_folder: Option<ProviderWorkingDirectory>,
}

/// The three resume inputs as their stored column values.
struct StoredResumeInputs {
    requested_mode: Option<String>,
    work_roots_json: Option<String>,
    scratch_folder: Option<String>,
}

impl ProviderSessionResumeInputs {
    /// The requested mode is stored as the caller gave it (the protocol puts
    /// no rule on it); the folders are validated paths.
    fn encode(&self) -> Result<StoredResumeInputs, ProviderOperationStoreError> {
        let work_roots_json = self
            .work_roots
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        Ok(StoredResumeInputs {
            requested_mode: self.requested_mode.clone(),
            work_roots_json,
            scratch_folder: self
                .scratch_folder
                .as_ref()
                .map(|folder| String::from(folder.clone())),
        })
    }

    /// Decodes stored columns; an invalid stored value is rejected, never
    /// coerced.
    fn decode(stored: StoredResumeInputs) -> Result<Self, ProviderOperationStoreError> {
        let work_roots = stored
            .work_roots_json
            .map(|json| {
                serde_json::from_str::<Vec<ProviderWorkingDirectory>>(&json)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            })
            .transpose()?;
        let scratch_folder = stored
            .scratch_folder
            .map(|folder| {
                ProviderWorkingDirectory::try_from(folder)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            })
            .transpose()?;
        Ok(Self {
            requested_mode: stored.requested_mode,
            work_roots,
            scratch_folder,
        })
    }
}

impl ProviderSessionRecord {
    fn validate(&self) -> Result<(), ProviderOperationStoreError> {
        let endpoint_id = String::from(self.target.endpoint.endpoint_id.clone());
        if collaboration_protocol::ProviderKind::from_canonical_endpoint_id(&endpoint_id).is_none()
            || self.created_by.session().is_some_and(|session| {
                session.endpoint.service_id != self.target.endpoint.service_id
            })
            || self.approver.session().is_some_and(|session| {
                session.endpoint.service_id != self.target.endpoint.service_id
            })
            || self.updated_at_ms < 0
        {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        Ok(())
    }
}

impl ProviderOperationStore {
    /// Atomically settle create/load/resume and make its target loadable after a restart.
    pub async fn settle_session_operation(
        &mut self,
        operation_id: &OperationId,
        record: &ProviderSessionRecord,
    ) -> Result<(), ProviderOperationStoreError> {
        record.validate()?;
        let operation = self
            .inspect(operation_id)
            .await?
            .ok_or(ProviderOperationStoreError::NotFound)?;
        let ConversationBindingIdentity::ExternalProvider { binding } = &operation.binding else {
            return Err(ProviderOperationStoreError::InvalidRecord);
        };
        if binding.endpoint != record.target.endpoint {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let target_service_id = String::from(record.target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let requested_policy_json = encode_json(&record.requested_policy)?;
        let created_by_json = encode_json(&record.created_by)?;
        let approver_json = encode_json(&record.approver)?;
        let resume = record.resume.encode()?;
        let mut transaction = self
            .transaction(sqlite_storage_maintenance::TransactionStart::Immediate)
            .await?;
        let updated = sqlx::query!(
            "UPDATE provider_operations SET
                target_service_id=?,target_endpoint_id=?,target_session_id=?,
                stage=?,effect=?,reconciliation_state=?,
                terminal_at_ms=MAX(admitted_at_ms,?),
                updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND stage=? AND operation_kind IN (?,?,?)
             AND (target_session_id IS NULL OR
                 (target_service_id=? AND target_endpoint_id=? AND target_session_id=?))",
            target_service_id,
            target_endpoint_id,
            target_session_id,
            super::provider_operation_store::encode_enum(ProviderOperationStage::Terminal)?,
            super::provider_operation_store::encode_enum(ProviderOperationEffect::Applied)?,
            super::provider_operation_store::encode_enum(ProviderReconciliationState::Confirmed)?,
            record.updated_at_ms,
            record.updated_at_ms,
            operation_id.as_str(),
            super::provider_operation_store::encode_enum(
                ProviderOperationStage::MayHaveDispatched
            )?,
            super::provider_operation_store::encode_enum(
                ProviderOperationKind::ConversationCreate
            )?,
            super::provider_operation_store::encode_enum(ProviderOperationKind::ConversationLoad)?,
            super::provider_operation_store::encode_enum(
                ProviderOperationKind::ConversationResume
            )?,
            target_service_id,
            target_endpoint_id,
            target_session_id,
        )
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        let saved = sqlx::query!(
            "INSERT INTO provider_session_records (
                target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                requested_mode,work_roots_json,scratch_folder
            ) SELECT ?,?,?,?,?,?,?,?,?,?,?
            WHERE NOT EXISTS (
                SELECT 1 FROM provider_session_records
                WHERE target_session_id=? AND registration_phase IS NOT NULL
                  AND NOT (target_service_id=? AND target_endpoint_id=?
                      AND registration_phase='registered' AND ?)
            )
            ON CONFLICT(target_service_id,target_endpoint_id,target_session_id) DO UPDATE SET
                working_directory=excluded.working_directory,
                requested_policy_json=excluded.requested_policy_json,
                approver_json=excluded.approver_json,
                updated_at_ms=excluded.updated_at_ms,
                requested_mode=COALESCE(excluded.requested_mode,provider_session_records.requested_mode),
                work_roots_json=COALESCE(excluded.work_roots_json,provider_session_records.work_roots_json),
                scratch_folder=COALESCE(excluded.scratch_folder,provider_session_records.scratch_folder)",
            target_service_id,
            target_endpoint_id,
            target_session_id,
            working_directory,
            requested_policy_json,
            created_by_json,
            approver_json,
            record.updated_at_ms,
            resume.requested_mode,
            resume.work_roots_json,
            resume.scratch_folder,
            target_session_id,
            target_service_id,
            target_endpoint_id,
            operation.operation_kind != ProviderOperationKind::ConversationCreate,
        )
        .execute(&mut *transaction)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::SessionIdCollision);
        }
        transaction.commit().await?;
        Ok(())
    }

    pub async fn record_session(
        &mut self,
        record: &ProviderSessionRecord,
    ) -> Result<(), ProviderOperationStoreError> {
        record.validate()?;
        let target_service_id = String::from(record.target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let requested_policy_json = encode_json(&record.requested_policy)?;
        let created_by_json = encode_json(&record.created_by)?;
        let approver_json = encode_json(&record.approver)?;
        let resume = record.resume.encode()?;
        let saved = sqlx::query!(
            "INSERT INTO provider_session_records (
                target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                requested_mode,work_roots_json,scratch_folder
            ) SELECT ?,?,?,?,?,?,?,?,?,?,?
            WHERE NOT EXISTS (
                SELECT 1 FROM provider_session_records
                WHERE target_session_id=? AND registration_phase IS NOT NULL
            )
            ON CONFLICT(target_service_id,target_endpoint_id,target_session_id) DO UPDATE SET
                working_directory=excluded.working_directory,
                requested_policy_json=excluded.requested_policy_json,
                approver_json=excluded.approver_json,
                updated_at_ms=excluded.updated_at_ms,
                requested_mode=COALESCE(excluded.requested_mode,provider_session_records.requested_mode),
                work_roots_json=COALESCE(excluded.work_roots_json,provider_session_records.work_roots_json),
                scratch_folder=COALESCE(excluded.scratch_folder,provider_session_records.scratch_folder)",
            target_service_id,
            target_endpoint_id,
            target_session_id,
            working_directory,
            requested_policy_json,
            created_by_json,
            approver_json,
            record.updated_at_ms,
            resume.requested_mode,
            resume.work_roots_json,
            resume.scratch_folder,
            target_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::SessionIdCollision);
        }
        Ok(())
    }

    /// Records the mode a session now runs after an explicit change the agent
    /// applied: the record's requested mode is the session's current mode,
    /// which a restore puts back (V6; owner Decision 3). A session the store
    /// holds no record of is NotFound.
    pub async fn record_session_mode(
        &mut self,
        target: &SessionRef,
        requested_mode: &str,
        updated_at_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        let target_service_id = String::from(target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(target.session_id.clone());
        let updated = sqlx::query!(
            "UPDATE provider_session_records
             SET requested_mode=?, updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND (registration_phase IS NULL OR registration_phase='registered')",
            requested_mode,
            updated_at_ms,
            target_service_id,
            target_endpoint_id,
            target_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::NotFound);
        }
        Ok(())
    }

    pub async fn session_record(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<ProviderSessionRecord>, ProviderOperationStoreError> {
        let target_service_id = String::from(target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(target.session_id.clone());
        let row = sqlx::query!(
            "SELECT working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                    requested_mode,work_roots_json,scratch_folder,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_secret_sealed,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
            target_service_id,
            target_endpoint_id,
            target_session_id,
        )
        .fetch_optional(&mut self.connection)
        .await?;
        let Some(row) = row else { return Ok(None) };
        if !(StoredProviderRegistration {
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_secret_sealed: row.central_secret_sealed,
            central_settlement_json: row.central_settlement_json,
        })
        .allows_session_read(target)?
        {
            return Ok(None);
        }
        let record = {
            let working_directory = ProviderWorkingDirectory::try_from(row.working_directory)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let requested_policy = serde_json::from_str(&row.requested_policy_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let created_by = serde_json::from_str(&row.created_by_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let approver = serde_json::from_str(&row.approver_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let record = ProviderSessionRecord {
                target: target.clone(),
                working_directory,
                requested_policy,
                created_by,
                approver,
                updated_at_ms: row.updated_at_ms,
                resume: ProviderSessionResumeInputs::decode(StoredResumeInputs {
                    requested_mode: row.requested_mode,
                    work_roots_json: row.work_roots_json,
                    scratch_folder: row.scratch_folder,
                })?,
            };
            record.validate()?;
            record
        };
        Ok(Some(record))
    }

    /// The durable provider inventory is the source for every front door's
    /// session list. Hub live state is overlaid after this read.
    pub async fn list_sessions(
        &mut self,
        endpoint: &EndpointRef,
    ) -> Result<Vec<ProviderSessionRecord>, ProviderOperationStoreError> {
        let target_service_id = String::from(endpoint.service_id.clone());
        let target_endpoint_id = String::from(endpoint.endpoint_id.clone());
        let rows = sqlx::query!(
            "SELECT target_session_id,working_directory,requested_policy_json,
                    created_by_json,approver_json,updated_at_ms,
                    requested_mode,work_roots_json,scratch_folder,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_secret_sealed,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=?
             ORDER BY updated_at_ms DESC,target_session_id ASC",
            target_service_id,
            target_endpoint_id,
        )
        .fetch_all(&mut self.connection)
        .await?;
        let mut sessions = Vec::new();
        for row in rows {
            let target = SessionRef {
                endpoint: endpoint.clone(),
                session_id: SessionId::try_from(row.target_session_id)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            };
            if !(StoredProviderRegistration {
                registration_phase: row.registration_phase,
                registration_attachment_json: row.registration_attachment_json,
                registration_launch_json: row.registration_launch_json,
                central_session_id: row.central_session_id,
                central_secret_sealed: row.central_secret_sealed,
                central_settlement_json: row.central_settlement_json,
            })
            .allows_session_read(&target)?
            {
                continue;
            }
            let record = ProviderSessionRecord {
                target,
                working_directory: ProviderWorkingDirectory::try_from(row.working_directory)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                requested_policy: serde_json::from_str(&row.requested_policy_json)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                created_by: serde_json::from_str(&row.created_by_json)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                approver: serde_json::from_str(&row.approver_json)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                updated_at_ms: row.updated_at_ms,
                resume: ProviderSessionResumeInputs::decode(StoredResumeInputs {
                    requested_mode: row.requested_mode,
                    work_roots_json: row.work_roots_json,
                    scratch_folder: row.scratch_folder,
                })?,
            };
            record.validate()?;
            sessions.push(record);
        }
        Ok(sessions)
    }
}

fn encode_json(value: &impl Serialize) -> Result<String, ProviderOperationStoreError> {
    serde_json::to_string(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

impl ProviderOperationStore {
    pub async fn record_provider_launch(
        &mut self,
        record: &ProviderSessionRecord,
        attachment: &ProviderRegistrationAttachment,
        launch: &ProviderRegistrationLaunch,
    ) -> Result<(), ProviderOperationStoreError> {
        record.validate()?;
        launch.validate_target(&record.target)?;
        let service_id = String::from(record.target.endpoint.service_id.clone());
        let endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let policy = encode_json(&record.requested_policy)?;
        let creator = encode_json(&record.created_by)?;
        let approver = encode_json(&record.approver)?;
        let resume = record.resume.encode()?;
        let attachment = encode_json(attachment)?;
        let launch = encode_json(launch)?;
        let inserted = sqlx::query!(
            "INSERT INTO provider_session_records (
                target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                requested_mode,work_roots_json,scratch_folder,
                registration_phase,registration_attachment_json,registration_launch_json
             ) SELECT ?,?,?,?,?,?,?,?,?,?,?,'launched',?,?
             WHERE NOT EXISTS (
                SELECT 1 FROM provider_session_records WHERE target_session_id=?
             )",
            service_id,
            endpoint_id,
            agent_session_id,
            working_directory,
            policy,
            creator,
            approver,
            record.updated_at_ms,
            resume.requested_mode,
            resume.work_roots_json,
            resume.scratch_folder,
            attachment,
            launch,
            agent_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        if inserted.rows_affected() == 0 {
            return Err(ProviderOperationStoreError::SessionIdCollision);
        }
        Ok(())
    }

    pub async fn provider_registration_state(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<ProviderRegistrationState>, ProviderOperationStoreError> {
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        sqlx::query_as!(
            StoredProviderRegistration,
            "SELECT registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_secret_sealed,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
            service_id,
            endpoint_id,
            agent_session_id,
        )
        .fetch_optional(&mut self.connection)
        .await?
        .map(|stored| stored.decode(target))
        .transpose()
    }

    pub async fn save_provider_registration(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        binding: &ProviderSessionBinding,
        now_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        let attachment = encode_json(attachment)?;
        let central_id = binding.central_session_id.as_str();
        let sealed_secret = binding.sealed_secret();
        let updated = sqlx::query!(
            "UPDATE provider_session_records SET
                registration_phase='registered',registration_launch_json=NULL,
                central_session_id=?,central_secret_sealed=?,updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_phase='launched' AND registration_attachment_json=?
               AND registration_launch_json IS NOT NULL AND central_session_id IS NULL
               AND central_secret_sealed IS NULL AND central_settlement_json IS NULL",
            central_id,
            sealed_secret,
            now_ms,
            service_id,
            endpoint_id,
            agent_session_id,
            attachment,
        )
        .execute_as_transaction(self)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        Ok(())
    }

    /// Both End and EndedSince apply the same terminal transition. A late
    /// answer can neither replace the first settlement nor reopen the row.
    pub async fn settle_provider_registration(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        ending: &ProviderSessionEnding,
        now_ms: i64,
    ) -> Result<bool, ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        let attachment = encode_json(attachment)?;
        let (central_id, settlement) = match ending {
            ProviderSessionEnding::Unbound => (None, None),
            ProviderSessionEnding::Settled {
                central_session_id,
                settlement,
            } => (
                Some(central_session_id.as_str()),
                Some(encode_json(settlement)?),
            ),
        };
        let updated = sqlx::query!(
            "UPDATE provider_session_records SET
                registration_phase='ended',registration_launch_json=NULL,
                central_session_id=?,central_secret_sealed=NULL,central_settlement_json=?,
                updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_attachment_json=?
               AND (registration_phase='launched' OR
                    (registration_phase='registered' AND central_session_id=?))",
            central_id,
            settlement,
            now_ms,
            service_id,
            endpoint_id,
            agent_session_id,
            attachment,
            central_id,
        )
        .execute_as_transaction(self)
        .await?;
        Ok(updated.rows_affected() == 1)
    }
}
