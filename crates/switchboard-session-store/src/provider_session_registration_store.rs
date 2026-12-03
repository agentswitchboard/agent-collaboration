//! SQLite transitions for a provider session's Central registration.

use crate::provider_operation_store::OneStatementWrite;
use crate::provider_session_registration::StoredProviderRegistration;
use crate::{
    ProviderOperationStore, ProviderOperationStoreError, ProviderRegistrationAttachment,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionEnding, ProviderSessionRecord,
};
use collaboration_protocol::SessionRef;
use serde::Serialize;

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
