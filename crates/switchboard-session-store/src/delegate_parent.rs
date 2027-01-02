#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    ProviderOperationStore, ProviderOperationStoreError as Error,
    provider_session_registration::StoredProviderRegistration,
};
use collaboration_protocol::{HumanId, ProviderIdentity, SessionRef};
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::{CentralSessionId, MachineId};

#[derive(Debug, PartialEq, Eq)]
pub enum StoredDelegateParent {
    LocalSession(SessionRef),
    RemoteCentralSession(CentralSessionId),
    Human { human_id: HumanId },
}

impl ProviderOperationStore {
    pub async fn session_target_by_central_id(
        &mut self,
        central_session_id: &CentralSessionId,
        machine_id: &MachineId,
    ) -> Result<Option<SessionRef>, Error> {
        let key = central_session_id.as_str();
        let Some(row) = sqlx::query!(
            "SELECT target_service_id,target_endpoint_id,target_session_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE central_session_id = ? AND registration_phase = 'registered'",
            key
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        else {
            return Ok(None);
        };
        let target = SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: row
                    .target_service_id
                    .try_into()
                    .map_err(|_| Error::InvalidRecord)?,
                endpoint_id: row
                    .target_endpoint_id
                    .try_into()
                    .map_err(|_| Error::InvalidRecord)?,
            },
            session_id: row
                .target_session_id
                .try_into()
                .map_err(|_| Error::InvalidRecord)?,
        };
        let state = StoredProviderRegistration {
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_settlement_json: row.central_settlement_json,
        }
        .decode(&target)?;
        let ProviderRegistrationState::Registered { attachment, .. } = &state else {
            return Err(Error::InvalidRecord);
        };
        Ok((&attachment.machine_id == machine_id
            && crate::provider_session_registration::allows_session_read(
                &state,
                &target,
                self.registration_read_scope.as_ref(),
            ))
        .then_some(target))
    }

    pub async fn delegate_parent(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<StoredDelegateParent>, Error> {
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        let Some(row) = sqlx::query!(
            "SELECT created_by_json,parent_central_session_id,registration_phase,
                    registration_attachment_json,registration_launch_json,central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
            service,
            endpoint,
            session
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        else {
            return Ok(None);
        };
        let registration = StoredProviderRegistration {
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_settlement_json: row.central_settlement_json,
        };
        if !registration.allows_session_read(target, self.registration_read_scope.as_ref())? {
            return Ok(None);
        }
        let parent = if let Some(id) = row.parent_central_session_id {
            StoredDelegateParent::RemoteCentralSession(
                CentralSessionId::try_from(id).map_err(|_| Error::InvalidRecord)?,
            )
        } else {
            match serde_json::from_str(&row.created_by_json).map_err(|_| Error::InvalidRecord)? {
                ProviderIdentity::Human { human_id } => StoredDelegateParent::Human { human_id },
                ProviderIdentity::Session(parent)
                    if parent.endpoint.service_id == target.endpoint.service_id =>
                {
                    StoredDelegateParent::LocalSession(parent)
                }
                ProviderIdentity::Session(_) => return Err(Error::InvalidRecord),
            }
        };
        Ok(Some(parent))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn set_parent_central_session_id(
        &mut self,
        target: &SessionRef,
        parent_central_session_id: &CentralSessionId,
    ) -> Result<(), Error> {
        use crate::provider_operation_store::OneStatementWrite;
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        self.note_binding_write(&session);
        let parent = parent_central_session_id.as_str();
        let result = sqlx::query!(
            "UPDATE provider_session_records SET parent_central_session_id=?
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND parent_central_session_id IS NULL",
            parent,
            service,
            endpoint,
            session
        )
        .execute_as_transaction(self)
        .await?;
        if result.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "delegate_parent_test.rs"]
mod tests;
