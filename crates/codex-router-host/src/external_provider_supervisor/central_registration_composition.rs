//! Compose the Mac registration owner and connect its retirement callback.

use super::ExternalProviderSupervisor;
use acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment;
use collaboration_protocol::SessionRef;
use std::sync::Arc;
use switchboard_approval_ports::{SessionBindingCustodyPort, SessionOwnerApprovalValues};
use switchboard_session_registration::{
    ApprovalSessionRecord, InvalidDefaultSessionWorkspace, ProviderSessionRegistration,
    WakeSessionProof,
};

impl ExternalProviderSupervisor {
    pub(crate) fn wake_session_proof(&self) -> WakeSessionProof {
        WakeSessionProof::new(Arc::downgrade(&self.inner.central_start_admission))
    }

    pub(crate) fn approval_session_record(&self) -> ApprovalSessionRecord {
        ApprovalSessionRecord::new(Arc::downgrade(&self.inner.central_start_admission))
    }

    /// Attaches composed Mac approval custody to every provider binding and session owner registry.
    pub(crate) fn attach_approval_custody(
        &self,
        attachment: AcpApprovalCustodyAttachment,
        session_binding_port: Arc<
            dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync,
        >,
        owner_values: Arc<SessionOwnerApprovalValues>,
    ) {
        for binding in self.inner.bindings.values() {
            let hook = crate::session_owner_approval_bindings::ApprovalBindingHook::new(
                attachment.clone(),
                Arc::clone(&session_binding_port),
                Arc::clone(&owner_values),
                Arc::clone(&self.inner.clock),
            );
            binding.owners.install_approval_binding_hook(hook);
            binding
                .connection
                .attach_approval_custody(attachment.clone());
        }
    }

    /// Host composition calls this before serving its provider entry points.
    pub(crate) fn require_central_start_authority(
        &self,
        calls: switchboard_message_system::CentralWorkPort,
        custody: codex_router_secret_store::data_key_custody::KeychainDataKeyCustody,
        router_root: &std::path::Path,
    ) {
        self.inner.central_start_admission.get_or_init(|| {
            let workspace = crate::router_settings::read_default_session_workspace(router_root)
                .map_err(|error| {
                    tracing::warn!(%error, "Router default session workspace unavailable");
                    InvalidDefaultSessionWorkspace
                });
            ProviderSessionRegistration::new(
                calls,
                custody,
                self.inner.store.clone(),
                self.inner.clock.clone(),
                workspace,
            )
        });
    }

    pub(crate) async fn start_central_registration_reconciliation(
        &self,
        status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    ) {
        let Some(registrar) = self.inner.central_start_admission.get().cloned() else {
            return;
        };
        let inner = Arc::downgrade(&self.inner);
        let stopped = self.inner.central_registration_stop.clone();
        let started = registrar
            .start_reconciliation(
                status,
                stopped,
                &self.inner.operation_tasks,
                move |target| {
                    let inner = inner.clone();
                    async move {
                        if let Some(inner) = inner.upgrade()
                            && let Some(binding) = inner.bindings.get(&target.endpoint)
                        {
                            let provider_session_id = String::from(target.session_id.clone());
                            binding
                                .connection
                                .notify_session_closed(&provider_session_id);
                            binding.owners.retire_approval_binding(&target);
                            binding.owners.retire_centrally_settled(&target).await;
                        }
                    }
                },
            )
            .await;
        if started.is_err() {
            tracing::warn!("Central session registration startup scan was unavailable");
        }
    }
}
