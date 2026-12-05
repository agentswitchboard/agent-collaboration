//! Wake authorization from the registrar's current durable session binding.

use std::sync::{OnceLock, Weak};

use central_link_protocol::SessionRequestProof;
use codex_router_secret_store::model::SecretStoreError;
use switchboard_message_system::{
    CentralWorkNextMove, CentralWorkRefusal, RegisteredWorkLink,
    session_proof::{
        LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
        RequestSessionProofRefusal,
    },
    wake_tool_port::{
        AdmittedLocalSession, LocalSessionCentralProof, LocalSessionProofProvider,
        WakeOperationFuture, WakeToolRefusal,
    },
};
use switchboard_session_store::{
    ProviderOperationStoreError, ProviderRegistrationRead, ReadableProviderRegistration,
};
use workspace_ids::SessionRef;

use super::{
    ProviderSessionRegistration, attachment_uses_enrollment, attachment_uses_link,
    credential_matches_binding, secret_context,
};

/// Uses the Host's registrar slot once startup has installed the read scope.
#[derive(Default)]
pub struct WakeSessionProof(Weak<OnceLock<ProviderSessionRegistration>>);

impl WakeSessionProof {
    pub fn new(registrar: Weak<OnceLock<ProviderSessionRegistration>>) -> Self {
        Self(registrar)
    }

    fn proof_for_address<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async move {
            let Some(slot) = self.0.upgrade() else {
                return Ok(None);
            };
            let registrar = slot.get().ok_or(WakeToolRefusal::NoCentralLink)?;
            registrar.proof_for_address(address).await
        })
    }
}

impl RequestSessionProofProvider for WakeSessionProof {
    fn current_local_binding<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call> {
        Box::pin(async move {
            let slot = self
                .0
                .upgrade()
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            let registrar = slot
                .get()
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            let enrollment = registrar
                .calls
                .current_local_enrollment()
                .await
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            let (target, attachment) = registrar
                .store
                .lock()
                .await
                .lookup_registered_attachment(&address.session_id)
                .await
                .map_err(|error| match error {
                    ProviderOperationStoreError::InvalidRecord
                    | ProviderOperationStoreError::InvalidIdentity => {
                        RequestSessionProofRefusal::NotRegistered
                    }
                    _ => RequestSessionProofRefusal::TemporarilyUnavailable,
                })?
                .ok_or(RequestSessionProofRefusal::NotRegistered)?;
            if attachment.machine_id != address.machine_id
                || !attachment_uses_enrollment(&attachment, &enrollment)
            {
                return Err(RequestSessionProofRefusal::NotRegistered);
            }
            if !registrar.read_custody.allows(&target) {
                return Err(RequestSessionProofRefusal::TemporarilyUnavailable);
            }
            Ok(())
        })
    }

    fn current_proof<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> RequestSessionProofFuture<'call> {
        Box::pin(async move {
            let slot = self
                .0
                .upgrade()
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            let registrar = slot
                .get()
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            let proof = registrar
                .proof_for_address(address)
                .await
                .map_err(|_| RequestSessionProofRefusal::TemporarilyUnavailable)?
                .ok_or(RequestSessionProofRefusal::NotRegistered)?;
            Ok(SessionRequestProof {
                central_session_id: proof.central_session_id,
                secret: proof.secret,
            })
        })
    }
}

impl LocalSessionProofProvider for WakeSessionProof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        self.proof_for_address(caller.address())
    }
}

impl LocalSessionProofProvider for ProviderSessionRegistration {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        self.proof_for_address(caller.address())
    }
}

impl ProviderSessionRegistration {
    fn proof_for_address<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async move {
            let Some((registered, link)) = self.read_wake_binding(address).await? else {
                return Ok(None);
            };
            let Some(credential) = self.read_wake_credential(&registered).await? else {
                return Ok(None);
            };
            let Ok(context) = secret_context(
                &registered.target,
                &registered.attachment,
                &registered.binding.central_session_id,
            ) else {
                return Ok(None);
            };
            let secret = match self
                .unseal_secret(&context, credential.sealed_secret())
                .await
            {
                Ok(secret) => secret,
                Err(SecretStoreError::KeyUnavailable | SecretStoreError::Filesystem { .. }) => {
                    return Err(WakeToolRefusal::NoCentralLink);
                }
                Err(_) => return Ok(None),
            };

            // Key custody may yield while the session ends, rotates, or the link is replaced.
            // Re-check the credential before the final binding+link check so no await follows
            // verifying that the registration and registered link are still active.
            let Some(current_credential) = self.read_wake_credential(&registered).await? else {
                return Ok(None);
            };
            if current_credential != credential {
                return Ok(None);
            }
            let Some((current, current_link)) = self.read_wake_binding(address).await? else {
                return Ok(None);
            };
            if current != registered {
                return Ok(None);
            }
            if current_link != link {
                return Err(WakeToolRefusal::NoCentralLink);
            }

            Ok(Some(LocalSessionCentralProof {
                organization_id: link.enrollment().organization_id.clone(),
                central_session_id: registered.binding.central_session_id,
                secret,
            }))
        })
    }

    async fn read_wake_credential(
        &self,
        registered: &ReadableProviderRegistration,
    ) -> Result<Option<switchboard_credentials_store::StoredSessionCredential>, WakeToolRefusal>
    {
        let credential = match self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&registered.binding.central_session_id)
            .await
        {
            Ok(Some(credential)) => credential,
            Ok(None)
            | Err(switchboard_credentials_store::SessionCredentialStoreError::InvalidRecord) => {
                return Ok(None);
            }
            Err(_) => return Err(WakeToolRefusal::TransportUnavailable),
        };
        if !credential_matches_binding(
            &credential,
            &registered.target,
            &registered.attachment,
            &registered.binding,
        ) {
            return Ok(None);
        }
        Ok(Some(credential))
    }
    async fn read_wake_binding(
        &self,
        address: &SessionRef,
    ) -> Result<Option<(ReadableProviderRegistration, RegisteredWorkLink)>, WakeToolRefusal> {
        let read = match self
            .store
            .lock()
            .await
            .lookup_provider_registration(&address.session_id)
            .await
        {
            Ok(Some(read)) => read,
            Ok(None)
            | Err(
                ProviderOperationStoreError::InvalidRecord
                | ProviderOperationStoreError::InvalidIdentity,
            ) => {
                return Ok(None);
            }
            Err(_) => return Err(WakeToolRefusal::TransportUnavailable),
        };
        let attachment = read.attachment();
        if attachment.machine_id != address.machine_id {
            return Ok(None);
        }
        let Some(link) = self
            .registered_link()
            .map(Some)
            .or_else(project_wake_link_refusal)?
        else {
            return Ok(None);
        };
        if !attachment_uses_link(attachment, &link) {
            return Ok(None);
        }
        match read {
            ProviderRegistrationRead::Withheld(_) => Err(WakeToolRefusal::NoCentralLink),
            ProviderRegistrationRead::Readable(registration) => Ok(Some((registration, link))),
        }
    }
}

fn project_wake_link_refusal(
    refusal: CentralWorkRefusal,
) -> Result<Option<RegisteredWorkLink>, WakeToolRefusal> {
    match refusal.valid_move() {
        // A later Host run can still hand off the durable Wake after this run stops.
        CentralWorkNextMove::Wait | CentralWorkNextMove::NoneForThisRun => {
            Err(WakeToolRefusal::NoCentralLink)
        }
        CentralWorkNextMove::EnrollThisMac | CentralWorkNextMove::EnrollThisMacAgain => Ok(None),
    }
}

#[cfg(test)]
#[path = "wake_session_proof_test.rs"]
mod tests;
