//! Wake authorization from the registrar's current durable session binding.

use std::sync::{Arc, OnceLock, Weak};

use central_link_protocol::SessionRequestProof;
use codex_router_secret_store::model::SecretStoreError;
use switchboard_message_system::keep_warm_tool_port::LocalToCentralSessionLookup;
use switchboard_message_system::{
    RegisteredWorkLink,
    session_proof::{
        LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
        RequestSessionProofRefusal,
    },
    wake_tool_port::{
        AdmittedLocalSession, LocalSessionCentralProof, LocalSessionProofProvider,
        WakeOperationFuture, WakeToolRefusal,
    },
};
use switchboard_session_store::ProviderOperationStoreError;
use switchboard_session_store_contracts::{ProviderRegistrationRead, ReadableProviderRegistration};
use workspace_ids::SessionRef;

use crate::wake_link_refusal::project_wake_link_refusal;

use super::{
    InteractiveSessionCredentials, ProviderSessionRegistration, attachment_uses_enrollment,
    attachment_uses_link, credential_matches_binding, secret_context,
};

/// Uses the Host's registrar slot once startup has installed the read scope, then the
/// admitted interactive sessions' credentials for any session the registrar does not own.
#[derive(Default)]
pub struct WakeSessionProof {
    registrar: Option<Weak<OnceLock<ProviderSessionRegistration>>>,
    interactive: Option<Weak<OnceLock<InteractiveSessionCredentials>>>,
}

/// The live owners custody consults, registrar first.
struct CustodyOwners {
    registrar: Option<Arc<OnceLock<ProviderSessionRegistration>>>,
    interactive: Option<Arc<OnceLock<InteractiveSessionCredentials>>>,
}

/// One proof owner as this provider sees it.
enum ProofOwner<Owner> {
    /// Never configured for this Host.
    Absent,
    /// Configured, but its Host run has dropped it: the Host is shutting down. Both wake
    /// proof and custody keep the caller retryable.
    Retired,
    /// Configured and alive; installed once startup reaches it.
    Live(Arc<OnceLock<Owner>>),
}

fn proof_owner<Owner>(slot: Option<&Weak<OnceLock<Owner>>>) -> ProofOwner<Owner> {
    match slot.map(Weak::upgrade) {
        None => ProofOwner::Absent,
        Some(None) => ProofOwner::Retired,
        Some(Some(live)) => ProofOwner::Live(live),
    }
}

impl WakeSessionProof {
    pub fn new(registrar: Weak<OnceLock<ProviderSessionRegistration>>) -> Self {
        Self {
            registrar: Some(registrar),
            interactive: None,
        }
    }

    /// Also answers for interactive sessions admitted with `codex-router session admit`.
    #[must_use]
    pub fn with_interactive_sessions(
        mut self,
        interactive: Weak<OnceLock<InteractiveSessionCredentials>>,
    ) -> Self {
        self.interactive = Some(interactive);
        self
    }

    fn proof_for_address<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async move {
            // `None` means the caller is not admitted. A retired owner means this Host run is
            // shutting down, and no owner at all means none was composed: neither says
            // anything about the caller, so both stay retryable, as custody keeps them.
            let registrar = proof_owner(self.registrar.as_ref());
            let interactive = proof_owner(self.interactive.as_ref());
            if matches!(registrar, ProofOwner::Retired)
                || matches!(interactive, ProofOwner::Retired)
                || (matches!(registrar, ProofOwner::Absent)
                    && matches!(interactive, ProofOwner::Absent))
            {
                return Err(WakeToolRefusal::NoCentralLink);
            }
            if let ProofOwner::Live(slot) = registrar {
                let registrar = slot.get().ok_or(WakeToolRefusal::NoCentralLink)?;
                if let Some(proof) = registrar.proof_for_address(address).await? {
                    return Ok(Some(proof));
                }
            }
            match interactive {
                ProofOwner::Live(slot) => match slot.get() {
                    Some(interactive) => interactive.proof_for_address(address).await,
                    None => Err(WakeToolRefusal::NoCentralLink),
                },
                ProofOwner::Absent | ProofOwner::Retired => Ok(None),
            }
        })
    }

    /// Custody answers only once every configured owner is alive and something is
    /// configured; a retiring Host's calls stay retryable.
    fn custody_owners(&self) -> Result<CustodyOwners, RequestSessionProofRefusal> {
        let registrar = match proof_owner(self.registrar.as_ref()) {
            ProofOwner::Retired => {
                return Err(RequestSessionProofRefusal::TemporarilyUnavailable);
            }
            ProofOwner::Live(slot) => Some(slot),
            ProofOwner::Absent => None,
        };
        let interactive = match proof_owner(self.interactive.as_ref()) {
            ProofOwner::Retired => {
                return Err(RequestSessionProofRefusal::TemporarilyUnavailable);
            }
            ProofOwner::Live(slot) => Some(slot),
            ProofOwner::Absent => None,
        };
        if registrar.is_none() && interactive.is_none() {
            return Err(RequestSessionProofRefusal::TemporarilyUnavailable);
        }
        Ok(CustodyOwners {
            registrar,
            interactive,
        })
    }

    async fn registrar_local_binding(
        registrar: &ProviderSessionRegistration,
        address: &SessionRef,
    ) -> Result<(), RequestSessionProofRefusal> {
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
    }

    async fn registrar_proof(
        registrar: &ProviderSessionRegistration,
        address: &SessionRef,
    ) -> Result<SessionRequestProof, RequestSessionProofRefusal> {
        let proof = registrar
            .proof_for_address(address)
            .await
            .map_err(|_| RequestSessionProofRefusal::TemporarilyUnavailable)?
            .ok_or(RequestSessionProofRefusal::NotRegistered)?;
        Ok(SessionRequestProof {
            central_session_id: proof.central_session_id,
            secret: proof.secret,
        })
    }
}

impl LocalToCentralSessionLookup for WakeSessionProof {
    fn central_id<'a>(
        &'a self,
        address: &'a SessionRef,
        link: &'a RegisteredWorkLink,
    ) -> switchboard_message_system::keep_warm_tool_port::KeepWarmOperationFuture<
        'a,
        Option<workspace_ids::CentralSessionId>,
    > {
        use switchboard_message_system::keep_warm_tool_port::KeepWarmToolRefusal;
        Box::pin(async move {
            let unavailable = || KeepWarmToolRefusal::TransportUnavailable {};
            let owners = self.custody_owners().map_err(|_| unavailable())?;
            if let Some(slot) = owners.registrar {
                let registrar = slot.get().ok_or_else(unavailable)?;
                if let Some((record, current)) = registrar
                    .read_wake_binding(address)
                    .await
                    .map_err(|_| unavailable())?
                {
                    if current != *link {
                        return Err(unavailable());
                    }
                    return Ok(Some(record.binding.central_session_id));
                }
            }
            let Some(slot) = owners.interactive else {
                return Ok(None);
            };
            let interactive = slot.get().ok_or_else(unavailable)?;
            if !interactive.interactive_proofs_open() {
                return Err(unavailable());
            }
            let Some((credential, current)) = interactive
                .read_proof_binding(address)
                .await
                .map_err(|_| unavailable())?
            else {
                return Ok(None);
            };
            if current != *link {
                return Err(unavailable());
            }
            Ok(Some(credential.central_session_id))
        })
    }
}

impl RequestSessionProofProvider for WakeSessionProof {
    fn current_local_binding<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call> {
        Box::pin(async move {
            let CustodyOwners {
                registrar,
                interactive,
            } = self.custody_owners()?;
            if let Some(slot) = registrar {
                let registrar = slot
                    .get()
                    .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
                match Self::registrar_local_binding(registrar, address).await {
                    Err(RequestSessionProofRefusal::NotRegistered) => {}
                    answered => return answered,
                }
            }
            let slot = interactive.ok_or(RequestSessionProofRefusal::NotRegistered)?;
            let interactive = slot
                .get()
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            interactive.current_local_binding(address).await
        })
    }

    fn current_proof<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> RequestSessionProofFuture<'call> {
        Box::pin(async move {
            let CustodyOwners {
                registrar,
                interactive,
            } = self.custody_owners()?;
            if let Some(slot) = registrar {
                let registrar = slot
                    .get()
                    .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
                match Self::registrar_proof(registrar, address).await {
                    Err(RequestSessionProofRefusal::NotRegistered) => {}
                    answered => return answered,
                }
            }
            let slot = interactive.ok_or(RequestSessionProofRefusal::NotRegistered)?;
            let interactive = slot
                .get()
                .ok_or(RequestSessionProofRefusal::TemporarilyUnavailable)?;
            let proof = interactive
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

#[cfg(test)]
#[path = "wake_session_proof_test.rs"]
mod tests;
