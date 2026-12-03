//! Wake authorization from the registrar's current durable session binding.

use std::sync::{OnceLock, Weak};

use switchboard_message_system::wake_tool_port::{
    AdmittedLocalSession, LocalSessionCentralProof, LocalSessionProofProvider, WakeOperationFuture,
    WakeToolRefusal,
};
use switchboard_session_store::{ProviderOperationStoreError, ReadableProviderRegistration};
use workspace_ids::SessionId;

use super::{ProviderSessionRegistration, attachment_uses_link};

/// Uses the Host's registrar slot once startup has installed the read scope.
#[derive(Default)]
pub struct WakeSessionProof(Weak<OnceLock<ProviderSessionRegistration>>);

impl WakeSessionProof {
    pub fn new(registrar: Weak<OnceLock<ProviderSessionRegistration>>) -> Self {
        Self(registrar)
    }
}

impl LocalSessionProofProvider for WakeSessionProof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async move {
            let Some(slot) = self.0.upgrade() else {
                return Ok(None);
            };
            let Some(registrar) = slot.get() else {
                return Ok(None);
            };
            registrar.proof_for(caller).await
        })
    }
}

impl LocalSessionProofProvider for ProviderSessionRegistration {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async move {
            let Ok(link) = self.registered_link() else {
                return Ok(None);
            };
            let address = caller.address();
            if address.machine_id != link.enrollment().machine_id {
                return Ok(None);
            }
            let Some(registered) = self.read_wake_binding(&address.session_id).await? else {
                return Ok(None);
            };
            if !attachment_uses_link(&registered.attachment, &link) {
                return Ok(None);
            }
            let Ok(secret) = self
                .open_binding(
                    &registered.target,
                    &registered.attachment,
                    &registered.binding,
                )
                .await
            else {
                return Ok(None);
            };

            // Key custody may yield while the session ends or the link changes.
            let current = self.read_wake_binding(&address.session_id).await?;
            if current.as_ref() != Some(&registered)
                || self.registered_link().as_ref().ok() != Some(&link)
            {
                return Ok(None);
            }
            Ok(Some(LocalSessionCentralProof {
                organization_id: link.enrollment().organization_id.clone(),
                central_session_id: registered.binding.central_session_id,
                secret,
            }))
        })
    }
}

impl ProviderSessionRegistration {
    async fn read_wake_binding(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<ReadableProviderRegistration>, WakeToolRefusal> {
        match self
            .store
            .lock()
            .await
            .readable_provider_registration(session_id)
            .await
        {
            Ok(binding) => Ok(binding),
            Err(
                ProviderOperationStoreError::InvalidRecord
                | ProviderOperationStoreError::InvalidIdentity,
            ) => Ok(None),
            Err(_) => Err(WakeToolRefusal::TransportUnavailable),
        }
    }
}
