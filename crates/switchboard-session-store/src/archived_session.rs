//! Separate from the live session resolver so a read cannot enable a restore.
use super::{
    ProviderOperationStore, ProviderOperationStoreError, StoredProviderRegistration,
    decode_provider_target,
};

use switchboard_session_store_contracts::{
    ArchivedSession, ProviderRegistrationState, ProviderSessionEnding, StoredEndCause,
    StoredSessionSettlement,
};
impl ProviderOperationStore {
    pub async fn archived_session(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<ArchivedSession>, ProviderOperationStoreError> {
        let target_session_id = session_id.as_str();
        let rows = sqlx::query!(
            "SELECT target_service_id,target_endpoint_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json,attachment_generation
             FROM provider_session_records
             WHERE target_session_id=?
             LIMIT 2",
            target_session_id,
        )
        .fetch_all(&mut self.connection)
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
            return Ok(None);
        };
        Ok(self
            .allows_attachment_read(&target, &attachment)
            .then_some(ArchivedSession {
                target,
                attachment,
                generation,
            }))
    }
}
