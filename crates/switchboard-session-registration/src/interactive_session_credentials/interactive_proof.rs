//! Session proof for admitted interactive sessions, read from `credentials.sqlite`.
//!
//! These answer only for sessions with no managed provider registration; the registrar's
//! own path answers first for Router-launched sessions.

use codex_router_secret_store::model::SecretStoreError;
use collaboration_protocol::SessionRef;
use switchboard_credentials_store::{SessionCredentialStoreError, StoredSessionCredential};
use switchboard_message_system::{
    RegisteredWorkLink,
    session_proof::RequestSessionProofRefusal,
    wake_tool_port::{LocalSessionCentralProof, WakeToolRefusal},
};
use workspace_ids::{CentralSessionId, WorkspaceId};

use super::{InteractiveSessionCredentials, credential_uses_enrollment, stored_session_ref};
use crate::{RegistrationFailure, wake_link_refusal::project_wake_link_refusal};

/// What an admitted interactive parent session contributes to a session start it requests.
pub(crate) struct InteractiveCreatorFacts {
    pub(crate) central_session_id: CentralSessionId,
    pub(crate) workspace_id: WorkspaceId,
    pub(crate) secret: fleet_identity_protocol::SessionSecret,
}

impl InteractiveSessionCredentials {
    fn notify_bearer_reload(&self) {
        self.reload_wake.notify_one();
    }

    /// Local custody check: the address has an interactive credential for the enrollment
    /// recorded for this Mac.
    pub(crate) async fn current_local_binding(
        &self,
        address: &workspace_ids::SessionRef,
    ) -> Result<(), RequestSessionProofRefusal> {
        if !self.interactive_proofs_open() {
            self.notify_bearer_reload();
            return Err(RequestSessionProofRefusal::TemporarilyUnavailable);
        }
        let enrollment = self
            .active_enrollment()
            .await
            .map_err(|_| RequestSessionProofRefusal::TemporarilyUnavailable)?
            .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
        let credential = self
            .credential_for(&address.session_id)
            .await
            .map_err(|_| RequestSessionProofRefusal::TemporarilyUnavailable)?
            .ok_or(RequestSessionProofRefusal::NotRegistered)?;
        let interactive = self
            .is_interactive(&credential)
            .await
            .map_err(|()| RequestSessionProofRefusal::TemporarilyUnavailable)?;
        if credential.machine_id != address.machine_id
            || !credential_uses_enrollment(&credential, &enrollment)
            || !interactive
        {
            return Err(RequestSessionProofRefusal::NotRegistered);
        }
        Ok(())
    }

    /// The Central proof for an admitted interactive session, or `None` when the address
    /// has no usable interactive credential on the current registered link.
    pub(crate) async fn proof_for_address(
        &self,
        address: &workspace_ids::SessionRef,
    ) -> Result<Option<LocalSessionCentralProof>, WakeToolRefusal> {
        // Until a reload has marked every stored credential bearer-required, a bearerless
        // call naming one could prove; answer nothing rather than risk it.
        if !self.interactive_proofs_open() {
            self.notify_bearer_reload();
            return Err(WakeToolRefusal::NoCentralLink);
        }
        let Some((credential, link)) = self.read_proof_binding(address).await? else {
            return Ok(None);
        };
        let secret = match self.unseal(&credential).await {
            Ok(secret) => secret,
            Err(SecretStoreError::KeyUnavailable | SecretStoreError::Filesystem { .. }) => {
                return Err(WakeToolRefusal::NoCentralLink);
            }
            Err(_) => return Ok(None),
        };
        // Key custody may yield while the credential or link changes; re-check both with no
        // await between the final check and the answer.
        let Some((current, current_link)) = self.read_proof_binding(address).await? else {
            return Ok(None);
        };
        if current != credential {
            return Ok(None);
        }
        if current_link != link {
            return Err(WakeToolRefusal::NoCentralLink);
        }
        Ok(Some(LocalSessionCentralProof {
            organization_id: link.enrollment().organization_id.clone(),
            central_session_id: credential.central_session_id,
            secret,
        }))
    }

    /// The parent facts for a session start requested by an admitted interactive session.
    /// `None` when `creator` is not an admitted interactive session on `link`. Only a
    /// bearer-authenticated creator reaches this, so it does not wait for the reload gate.
    pub(crate) async fn creator_facts(
        &self,
        link: &RegisteredWorkLink,
        creator: &SessionRef,
    ) -> Result<Option<InteractiveCreatorFacts>, RegistrationFailure> {
        let Ok(agent_session_id) =
            workspace_ids::SessionId::try_from(String::from(creator.session_id.clone()))
        else {
            return Ok(None);
        };
        let Some(credential) = self
            .credential_for(&agent_session_id)
            .await
            .map_err(|_| RegistrationFailure::Store)?
        else {
            return Ok(None);
        };
        if stored_session_ref(&credential).as_ref() != Some(creator)
            || !credential_uses_enrollment(&credential, link.enrollment())
        {
            return Ok(None);
        }
        let secret = self.unseal_creator_secret(&credential).await?;
        Ok(Some(InteractiveCreatorFacts {
            central_session_id: credential.central_session_id,
            workspace_id: credential.workspace_id,
            secret,
        }))
    }

    /// Recover a saved interactive creator when a launched child's record only holds its Central id.
    pub(crate) async fn creator_secret_by_central_id(
        &self,
        link: &RegisteredWorkLink,
        central_session_id: &CentralSessionId,
    ) -> Result<Option<fleet_identity_protocol::SessionSecret>, RegistrationFailure> {
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(central_session_id)
            .await;
        let credential = match credential {
            Ok(Some(credential)) => credential,
            Ok(None) | Err(SessionCredentialStoreError::InvalidRecord) => return Ok(None),
            Err(_) => return Err(RegistrationFailure::Store),
        };
        if !credential_uses_enrollment(&credential, link.enrollment())
            || !self
                .is_interactive(&credential)
                .await
                .map_err(|()| RegistrationFailure::Store)?
        {
            return Ok(None);
        }
        self.unseal_creator_secret(&credential).await.map(Some)
    }

    async fn unseal_creator_secret(
        &self,
        credential: &StoredSessionCredential,
    ) -> Result<fleet_identity_protocol::SessionSecret, RegistrationFailure> {
        self.unseal(credential).await.map_err(|error| match error {
            SecretStoreError::KeyUnavailable | SecretStoreError::Filesystem { .. } => {
                RegistrationFailure::KeyUnavailable
            }
            _ => RegistrationFailure::Authority,
        })
    }

    pub(crate) async fn read_proof_binding(
        &self,
        address: &workspace_ids::SessionRef,
    ) -> Result<Option<(StoredSessionCredential, RegisteredWorkLink)>, WakeToolRefusal> {
        let Some(credential) = self
            .credential_for(&address.session_id)
            .await
            .map_err(|_| WakeToolRefusal::TransportUnavailable)?
        else {
            return Ok(None);
        };
        if credential.machine_id != address.machine_id
            || !self
                .is_interactive(&credential)
                .await
                .map_err(|()| WakeToolRefusal::TransportUnavailable)?
        {
            return Ok(None);
        }
        let Some(link) = self
            .calls
            .registered_link()
            .map(Some)
            .or_else(project_wake_link_refusal)?
        else {
            return Ok(None);
        };
        if !credential_uses_enrollment(&credential, link.enrollment()) {
            return Ok(None);
        }
        Ok(Some((credential, link)))
    }

    pub(super) async fn is_interactive(
        &self,
        credential: &StoredSessionCredential,
    ) -> Result<bool, ()> {
        let Some(session) = stored_session_ref(credential) else {
            return Ok(false);
        };
        self.is_managed(&session)
            .await
            .map(|managed| !managed)
            .map_err(|_| ())
    }
}
