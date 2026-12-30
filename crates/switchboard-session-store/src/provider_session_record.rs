//! Durable provider session metadata needed for load-on-demand and approvals.
use crate::provider_operation_store::OneStatementWrite;
use crate::provider_session_registration::StoredProviderRegistration;
use crate::{ProviderOperationStore, ProviderOperationStoreError};
use collaboration_protocol::{
    ConversationBindingIdentity, EndpointRef, OperationId, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState,
    ProviderWorkingDirectory, SessionId, SessionRef,
};
pub use delegate_parent::StoredDelegateParent;
use serde::Serialize;
use switchboard_session_store_contracts::{
    ProviderSessionRecord, ProviderSessionResumeInputs, SessionDesiredState, decode_pin,
};
#[path = "session_desired_state.rs"]
mod session_desired_state;
use session_desired_state::decode_desired_state;

/// The resume inputs as their stored column values.
struct StoredResumeInputs {
    requested_mode: Option<String>,
    work_roots_json: Option<String>,
    scratch_folder: Option<String>,
    provider_resume_session_id: Option<String>,
}

impl StoredResumeInputs {
    /// The requested mode is stored as the caller gave it (the protocol puts
    /// no rule on it); the folders are validated paths.
    fn encode(resume: &ProviderSessionResumeInputs) -> Result<Self, ProviderOperationStoreError> {
        let work_roots_json = resume
            .work_roots
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        Ok(StoredResumeInputs {
            provider_resume_session_id: resume.provider_resume_session_id.clone().map(String::from),
            requested_mode: resume.requested_mode.clone(),
            work_roots_json,
            scratch_folder: resume
                .scratch_folder
                .as_ref()
                .map(|folder| String::from(folder.clone())),
        })
    }

    /// Decodes stored columns; an invalid stored value is rejected, never
    /// coerced.
    fn decode(self) -> Result<ProviderSessionResumeInputs, ProviderOperationStoreError> {
        let work_roots = self
            .work_roots_json
            .map(|json| {
                serde_json::from_str::<Vec<ProviderWorkingDirectory>>(&json)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            })
            .transpose()?;
        let scratch_folder = self
            .scratch_folder
            .map(|folder| {
                ProviderWorkingDirectory::try_from(folder)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)
            })
            .transpose()?;
        Ok(ProviderSessionResumeInputs {
            provider_resume_session_id: self
                .provider_resume_session_id
                .map(SessionId::try_from)
                .transpose()
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            requested_mode: self.requested_mode,
            work_roots,
            scratch_folder,
        })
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
        if record.desired_state != SessionDesiredState::Open {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        let operation = self
            .inspect(operation_id)
            .await?
            .ok_or(ProviderOperationStoreError::NotFound)?;
        let ConversationBindingIdentity::ExternalProvider { binding } = &operation.binding else {
            return Err(ProviderOperationStoreError::InvalidRecord);
        };
        if binding.endpoint != record.target.endpoint
            || (operation.operation_kind == ProviderOperationKind::ConversationCreate
                && operation.antigravity_account_id != record.antigravity_account_id)
        {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let target_service_id = String::from(record.target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let requested_policy_json = encode_json(&record.requested_policy)?;
        let created_by_json = encode_json(&record.created_by)?;
        let approver_json = encode_json(&record.approver)?;
        let resume = StoredResumeInputs::encode(&record.resume)?;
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
                requested_mode,work_roots_json,scratch_folder,provider_resume_session_id,antigravity_account_id
            ) SELECT ?,?,?,?,?,?,?,?,?,?,?,?,?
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
                provider_resume_session_id=COALESCE(excluded.provider_resume_session_id,provider_session_records.provider_resume_session_id),
                scratch_folder=COALESCE(excluded.scratch_folder,provider_session_records.scratch_folder),
                antigravity_account_id=COALESCE(excluded.antigravity_account_id,provider_session_records.antigravity_account_id)
             WHERE provider_session_records.antigravity_account_id IS excluded.antigravity_account_id
               AND provider_session_records.desired_state='open' AND provider_session_records.closed_at_ms IS NULL",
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
            resume.provider_resume_session_id,
            record.antigravity_account_id.map(|id|id.to_string()),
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
        if record.desired_state != SessionDesiredState::Open {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        let target_service_id = String::from(record.target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let requested_policy_json = encode_json(&record.requested_policy)?;
        let created_by_json = encode_json(&record.created_by)?;
        let approver_json = encode_json(&record.approver)?;
        let resume = StoredResumeInputs::encode(&record.resume)?;
        let saved = sqlx::query!(
            "INSERT INTO provider_session_records (
                target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                requested_mode,work_roots_json,scratch_folder,provider_resume_session_id,antigravity_account_id
            ) SELECT ?,?,?,?,?,?,?,?,?,?,?,?,?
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
                provider_resume_session_id=COALESCE(excluded.provider_resume_session_id,provider_session_records.provider_resume_session_id),
                scratch_folder=COALESCE(excluded.scratch_folder,provider_session_records.scratch_folder),
                antigravity_account_id=COALESCE(excluded.antigravity_account_id,provider_session_records.antigravity_account_id)
             WHERE provider_session_records.antigravity_account_id IS excluded.antigravity_account_id",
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
            resume.provider_resume_session_id,
            record.antigravity_account_id.map(|id|id.to_string()),
            target_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::SessionIdCollision);
        }
        Ok(())
    }

    pub async fn record_provider_resume_session_id(
        &mut self,
        target: &SessionRef,
        resume_session_id: &SessionId,
        updated_at_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        let resume = String::from(resume_session_id.clone());
        let updated = sqlx::query!(
            "UPDATE provider_session_records
             SET provider_resume_session_id=?, updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND (registration_phase IS NULL OR registration_phase='registered')",
            resume,
            updated_at_ms,
            service,
            endpoint,
            session
        )
        .execute_as_transaction(self)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::NotFound);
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

    /// Work admission preserves the exact record's visibility and validation
    /// while reading closure and settlement information in the same snapshot.
    pub async fn session_state_for_target(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<(SessionDesiredState, u64)>, ProviderOperationStoreError> {
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let id = String::from(target.session_id.clone());
        let Some(row) = sqlx::query_file!(
            "src/queries/session_state_for_target.sql",
            service,
            endpoint,
            id
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        else {
            return Ok(None);
        };
        let (state, count) = session_desired_state::decode_work_state(
            &row.desired_state,
            row.closed_at_ms,
            row.closed_count,
            row.registration_phase.as_deref(),
            row.attachment_generation,
        )?;
        let record = ExactSessionRow {
            desired_state: row.desired_state,
            closed_at_ms: row.closed_at_ms,
            working_directory: row.working_directory,
            requested_policy_json: row.requested_policy_json,
            created_by_json: row.created_by_json,
            approver_json: row.approver_json,
            updated_at_ms: row.updated_at_ms,
            requested_mode: row.requested_mode,
            work_roots_json: row.work_roots_json,
            scratch_folder: row.scratch_folder,
            provider_resume_session_id: row.provider_resume_session_id,
            antigravity_account_id: row.antigravity_account_id,
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_settlement_json: row.central_settlement_json,
        };
        Ok(record
            .decode(target, state, self.registration_read_scope.as_ref())?
            .map(|record| (record.desired_state, count)))
    }

    pub async fn session_record(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<ProviderSessionRecord>, ProviderOperationStoreError> {
        let target_service_id = String::from(target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(target.session_id.clone());
        let row = sqlx::query_as!(ExactSessionRow,
            "SELECT working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                    desired_state,closed_at_ms,
                    requested_mode,work_roots_json,scratch_folder,provider_resume_session_id,antigravity_account_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
            target_service_id,
            target_endpoint_id,
            target_session_id,
        )
        .fetch_optional(self.connection_mut().await?)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let desired_state = decode_desired_state(&row.desired_state, row.closed_at_ms)?;
        row.decode(target, desired_state, self.registration_read_scope.as_ref())
    }

    /// The durable provider inventory is the source for every front door's
    /// session list. Hub live state is overlaid after this read.
    pub async fn list_sessions(
        &mut self,
        endpoint: &EndpointRef,
    ) -> Result<Vec<ProviderSessionRecord>, ProviderOperationStoreError> {
        let target_service_id = String::from(endpoint.service_id.clone());
        let target_endpoint_id = String::from(endpoint.endpoint_id.clone());
        use sqlx::{FromRow, Row};
        let rows = sqlx::query(include_str!("queries/list_provider_sessions.sql"))
            .bind(target_service_id)
            .bind(&target_endpoint_id)
            .fetch_all(self.connection_mut().await?)
            .await?;
        let mut sessions = Vec::new();
        let mut skipped_ids = Vec::new();
        let mut count = 0usize;
        for row in rows {
            match ListedSessionRow::from_row(&row)
                .map_err(ProviderOperationStoreError::from)
                .and_then(|row| row.decode(endpoint, self.registration_read_scope.as_ref()))
            {
                Ok(Some(record)) => sessions.push(record),
                Ok(None) => {}
                Err(_) => {
                    count += 1;
                    if skipped_ids.len() < 20 {
                        let stored_id = row
                            .try_get::<String, _>("target_session_id")
                            .ok()
                            .filter(|id| id.parse::<workspace_ids::SessionId>().is_ok())
                            .unwrap_or_else(|| "unreadable".to_owned());
                        skipped_ids.push(stored_id);
                    }
                }
            }
        }
        if count > 0 {
            tracing::error!(
                agent_program = ?target_endpoint_id,
                count,
                ?skipped_ids,
                "skipping unreadable provider sessions"
            );
        }
        Ok(sessions)
    }
}

struct ExactSessionRow {
    desired_state: String,
    closed_at_ms: Option<i64>,
    working_directory: String,
    requested_policy_json: String,
    created_by_json: String,
    approver_json: String,
    updated_at_ms: i64,
    requested_mode: Option<String>,
    work_roots_json: Option<String>,
    scratch_folder: Option<String>,
    provider_resume_session_id: Option<String>,
    antigravity_account_id: Option<String>,
    registration_phase: Option<String>,
    registration_attachment_json: Option<String>,
    registration_launch_json: Option<String>,
    central_session_id: Option<String>,
    central_settlement_json: Option<String>,
}

impl ExactSessionRow {
    fn decode(
        self,
        target: &SessionRef,
        desired_state: SessionDesiredState,
        scope: Option<&crate::provider_session_registration::RegistrationReadScope>,
    ) -> Result<Option<ProviderSessionRecord>, ProviderOperationStoreError> {
        if !(StoredProviderRegistration {
            registration_phase: self.registration_phase,
            registration_attachment_json: self.registration_attachment_json,
            registration_launch_json: self.registration_launch_json,
            central_session_id: self.central_session_id,
            central_settlement_json: self.central_settlement_json,
        })
        .allows_session_read(target, scope)?
        {
            return Ok(None);
        }
        let record = {
            let working_directory = ProviderWorkingDirectory::try_from(self.working_directory)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let requested_policy = serde_json::from_str(&self.requested_policy_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let created_by = serde_json::from_str(&self.created_by_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let approver = serde_json::from_str(&self.approver_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
            let record = ProviderSessionRecord {
                desired_state,
                antigravity_account_id: decode_pin(self.antigravity_account_id)?,
                target: target.clone(),
                working_directory,
                requested_policy,
                created_by,
                approver,
                updated_at_ms: self.updated_at_ms,
                resume: StoredResumeInputs {
                    requested_mode: self.requested_mode,
                    work_roots_json: self.work_roots_json,
                    scratch_folder: self.scratch_folder,
                    provider_resume_session_id: self.provider_resume_session_id,
                }
                .decode()?,
            };
            record.validate()?;
            record
        };
        Ok(Some(record))
    }
}

impl ListedSessionRow {
    fn decode(
        self,
        endpoint: &EndpointRef,
        scope: Option<&crate::provider_session_registration::RegistrationReadScope>,
    ) -> Result<Option<ProviderSessionRecord>, ProviderOperationStoreError> {
        let target = SessionRef {
            endpoint: endpoint.clone(),
            session_id: SessionId::try_from(self.target_session_id)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
        };
        if !(StoredProviderRegistration {
            registration_phase: self.registration_phase,
            registration_attachment_json: self.registration_attachment_json,
            registration_launch_json: self.registration_launch_json,
            central_session_id: self.central_session_id,
            central_settlement_json: self.central_settlement_json,
        })
        .allows_session_read(&target, scope)?
        {
            return Ok(None);
        }
        let record = ProviderSessionRecord {
            desired_state: decode_desired_state(&self.desired_state, self.closed_at_ms)?,
            antigravity_account_id: decode_pin(self.antigravity_account_id)?,
            target,
            working_directory: ProviderWorkingDirectory::try_from(self.working_directory)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            requested_policy: serde_json::from_str(&self.requested_policy_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            created_by: serde_json::from_str(&self.created_by_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            approver: serde_json::from_str(&self.approver_json)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            updated_at_ms: self.updated_at_ms,
            resume: StoredResumeInputs {
                requested_mode: self.requested_mode,
                work_roots_json: self.work_roots_json,
                scratch_folder: self.scratch_folder,
                provider_resume_session_id: self.provider_resume_session_id,
            }
            .decode()?,
        };
        // Sessions saved before account pins cannot be routed to a profile.
        if record.is_legacy_unpinned_antigravity() {
            record.validate_common()?;
            return Ok(None);
        }
        record.validate()?;
        Ok(Some(record))
    }
}

#[derive(sqlx::FromRow)]
struct ListedSessionRow {
    target_session_id: String,
    desired_state: String,
    closed_at_ms: Option<i64>,
    working_directory: String,
    requested_policy_json: String,
    created_by_json: String,
    approver_json: String,
    updated_at_ms: i64,
    requested_mode: Option<String>,
    work_roots_json: Option<String>,
    scratch_folder: Option<String>,
    provider_resume_session_id: Option<String>,
    antigravity_account_id: Option<String>,
    registration_phase: Option<String>,
    registration_attachment_json: Option<String>,
    registration_launch_json: Option<String>,
    central_session_id: Option<String>,
    central_settlement_json: Option<String>,
}

fn encode_json(value: &impl Serialize) -> Result<String, ProviderOperationStoreError> {
    serde_json::to_string(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

#[path = "delegate_parent.rs"]
mod delegate_parent;

#[path = "provider_session_registration_store.rs"]
mod managed_registration;

#[path = "provider_turn_history.rs"]
mod provider_turn_history;
pub use provider_turn_history::PendingRestartTurn;
