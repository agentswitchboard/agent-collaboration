//! Separate from the live session resolver so a read cannot enable a restore.
use super::{
    OneStatementWrite, ProviderOperationStore, ProviderOperationStoreError,
    ProviderRegistrationAttachment, SessionRef, StoredProviderRegistration, decode_provider_target,
    encode_json,
};

use switchboard_session_store_contracts::{
    ArchivedSession, ProviderRegistrationState, ProviderSessionEnding, StoredEndCause,
    StoredSessionSettlement,
};
impl ProviderOperationStore {
    /// Persist the last verified generation before erasing the credential. Only
    /// the same registered binding may acquire this recovery marker.
    pub async fn save_attachment_generation(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        central_id: &workspace_ids::CentralSessionId,
        generation: workspace_ids::AttachmentGeneration,
        now_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let generation = i64::try_from(generation.get())
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_id = String::from(target.session_id.clone());
        self.note_binding_write(&agent_id);
        let attachment = encode_json(attachment)?;
        let central_id = central_id.as_str();
        let saved = sqlx::query!(
            "UPDATE provider_session_records SET
                attachment_generation=?,updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_phase='registered' AND registration_attachment_json=?
               AND central_session_id=?",
            generation,
            now_ms,
            service_id,
            endpoint_id,
            agent_id,
            attachment,
            central_id,
        )
        .execute_as_transaction(self)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        Ok(())
    }

    async fn settlement_with_generation(
        &mut self,
        target_session_id: &str,
    ) -> Result<
        Option<(
            SessionRef,
            ProviderRegistrationState,
            workspace_ids::AttachmentGeneration,
        )>,
        ProviderOperationStoreError,
    > {
        let rows = sqlx::query!(
            "SELECT target_service_id,target_endpoint_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json,attachment_generation
             FROM provider_session_records
             WHERE target_session_id=?
             LIMIT 2",
            target_session_id,
        )
        .fetch_all(self.connection_mut().await?)
        .await?;
        let mut rows = rows.into_iter();
        let (Some(row), None) = (rows.next(), rows.next()) else {
            return Ok(None);
        };
        let target = decode_provider_target(
            row.target_service_id,
            row.target_endpoint_id,
            target_session_id.to_owned(),
        )?;

        let Some(stored) = row.attachment_generation else {
            return Ok(None);
        };
        let generation = workspace_ids::AttachmentGeneration::try_from(stored)
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        let state = StoredProviderRegistration {
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_settlement_json: row.central_settlement_json,
        }
        .decode(&target)?;
        Ok(Some((target, state, generation)))
    }

    /// A registered row with a saved generation already has a Central ending.
    /// Startup must wait for EndedSessionsSince instead of issuing a second End.
    pub async fn awaiting_settlement(
        &mut self,
        target: &SessionRef,
    ) -> Result<bool, ProviderOperationStoreError> {
        Ok(matches!(
            self.settlement_with_generation(&String::from(target.session_id.clone())).await?,
            Some((saved, ProviderRegistrationState::Registered { .. }, _)) if saved == *target
        ))
    }

    pub async fn archived_session(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<ArchivedSession>, ProviderOperationStoreError> {
        let Some((target, state, generation)) =
            self.settlement_with_generation(session_id.as_str()).await?
        else {
            return Ok(None);
        };
        Ok(self.readable_archive(target, state, generation))
    }

    pub async fn list_archived_sessions(
        &mut self,
    ) -> Result<Vec<ArchivedSession>, ProviderOperationStoreError> {
        let rows = sqlx::query_file!("src/queries/archives/archived_sessions.sql")
            .fetch_all(self.connection_mut().await?)
            .await?;
        let mut archives = Vec::new();
        for row in rows {
            let decode = || {
                let target = decode_provider_target(
                    row.target_service_id,
                    row.target_endpoint_id,
                    row.target_session_id,
                )?;
                let generation = row
                    .attachment_generation
                    .and_then(|value| workspace_ids::AttachmentGeneration::try_from(value).ok())
                    .ok_or(ProviderOperationStoreError::InvalidRecord)?;
                let state = StoredProviderRegistration {
                    registration_phase: row.registration_phase,
                    registration_attachment_json: row.registration_attachment_json,
                    registration_launch_json: row.registration_launch_json,
                    central_session_id: row.central_session_id,
                    central_settlement_json: row.central_settlement_json,
                }
                .decode(&target)?;
                Ok::<_, ProviderOperationStoreError>(
                    self.readable_archive(target, state, generation),
                )
            };
            match decode() {
                Ok(Some(archive)) => archives.push(archive),
                Ok(None) => {}
                Err(_) => tracing::error!("skipped unreadable archived session"),
            }
        }
        Ok(archives)
    }

    fn readable_archive(
        &self,
        target: SessionRef,
        state: ProviderRegistrationState,
        generation: workspace_ids::AttachmentGeneration,
    ) -> Option<ArchivedSession> {
        let ProviderRegistrationState::Ended {
            attachment,
            ending:
                ProviderSessionEnding::Settled {
                    settlement:
                        StoredSessionSettlement::Ended {
                            cause: StoredEndCause::EndedForGood {},
                            ..
                        },
                    ..
                },
        } = state
        else {
            return None;
        };
        self.allows_attachment_read(&target, &attachment)
            .then_some(ArchivedSession {
                target,
                attachment,
                generation,
            })
    }
}

#[cfg(test)]
#[path = "archives/archived_session_test.rs"]
mod tests;
