//! Compose the Mac registration owner and connect its retirement callback.

use super::ExternalProviderSupervisor;
use acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment;
use collaboration_protocol::SessionRef;
use std::sync::Arc;
use switchboard_approval_ports::{SessionBindingCustodyPort, SessionOwnerApprovalValues};
use switchboard_session_registration::{ApprovalSessionRecord, ProviderSessionRegistration};

#[cfg(any(test, feature = "test-support"))]
use switchboard_session_registration::WakeSessionProof;

impl ExternalProviderSupervisor {
    pub(crate) fn registration_slot(
        &self,
    ) -> Arc<std::sync::OnceLock<ProviderSessionRegistration>> {
        Arc::clone(&self.inner.central_start_admission)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn wake_session_proof(&self) -> WakeSessionProof {
        WakeSessionProof::new(Arc::downgrade(&self.inner.central_start_admission))
    }

    pub(crate) fn approval_session_record(&self) -> ApprovalSessionRecord {
        ApprovalSessionRecord::new(Arc::downgrade(&self.inner.central_start_admission))
    }

    /// Attaches composed Mac approval custody to every provider binding and session owner registry,
    /// isolating each provider endpoint's local session-binding table so identical provider session
    /// IDs across endpoints never collide.
    pub(crate) fn attach_approval_custody(
        &self,
        attachment: AcpApprovalCustodyAttachment,
        session_binding_port: Arc<
            dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync,
        >,
        owner_values: Arc<SessionOwnerApprovalValues>,
    ) {
        let clock = self.inner.clock.clone();
        let attach: Arc<super::account_doors::AttachDoorHook> = Arc::new(move |binding| {
            let endpoint_attachment = attachment.for_endpoint();
            let reg_attachment = endpoint_attachment.clone();
            let ret_attachment = endpoint_attachment.clone();
            // Hold a `Weak` back-reference to break the `owners <-> connection` ownership cycle
            // so `SessionOwnerRegistry` and provider storage drop cleanly on runtime shutdown.
            let close_connection = Arc::downgrade(&binding.connection);
            let hook =
                switchboard_approval_custody::SessionOwnerApprovalBindings::with_close_notifier(
                    Arc::clone(&session_binding_port),
                    Arc::clone(&owner_values),
                    Arc::clone(&clock),
                    move |provider_session_id, local_binding| {
                        reg_attachment
                            .register_local_session_binding(provider_session_id, local_binding);
                    },
                    move |provider_session_id, local_binding| {
                        ret_attachment
                            .retire_local_session_binding(provider_session_id, local_binding);
                    },
                    move |provider_session_id, &(incarnation, generation)| {
                        if let Some(connection) = close_connection.upgrade() {
                            connection.notify_session_closed_for_run(
                                provider_session_id,
                                incarnation,
                                generation,
                            );
                        }
                    },
                );
            binding.owners.install_approval_binding_hook(hook);
            binding
                .connection
                .attach_approval_custody(endpoint_attachment);
        });
        for entry in self.inner.endpoints.values() {
            entry.install_attachment(|hooks| hooks.approval_hook = Some(attach.clone()));
        }
    }

    /// Host composition calls this before serving its provider entry points.
    pub(crate) fn require_central_start_authority(
        &self,
        store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
        calls: switchboard_message_system::CentralWorkPort,
        custody: codex_router_secret_store::data_key_custody::KeychainDataKeyCustody,
        credentials: Arc<tokio::sync::Mutex<switchboard_credentials_store::CredentialsStore>>,
        router_root: &std::path::Path,
    ) {
        self.inner.central_start_admission.get_or_init(|| {
            let workspace = Some(crate::router_settings::workspace_preferences(router_root));
            ProviderSessionRegistration::new(
                calls,
                custody,
                store,
                credentials,
                self.inner.clock.clone(),
                workspace,
            )
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn start_central_registration_reconciliation(
        &self,
        status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    ) {
        self.start_registration_with_codex(status, |_| {}).await;
    }

    pub(crate) async fn start_registration_with_codex(
        &self,
        status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
        close_codex: impl Fn(&SessionRef) + Send + Sync + 'static,
    ) {
        let Some(registrar) = self.inner.central_start_admission.get().cloned() else {
            return;
        };
        self.start_session_title_producer(&registrar);
        let inner = Arc::downgrade(&self.inner);
        let stopped = self.inner.central_registration_stop.clone();
        let started = registrar
            .start_reconciliation(
                status,
                stopped,
                &self.inner.operation_tasks,
                |error| {
                    tracing::warn!(
                        error = ?error,
                        "startup registration snapshot retry failed; keeping reads withheld until next sweep"
                    );
                },
                move |target| {
                    close_codex(&target);
                    let inner = inner.clone();
                    async move {
                        if let Some(inner) = inner.upgrade() {
                            inner.revoke_session_mcp_token(&target);
                            if let Some(binding) = inner.for_session(&target) {
                                let provider_session_id = String::from(target.session_id.clone());
                                binding
                                    .connection
                                    .notify_session_closed(&provider_session_id);
                                binding.owners.retire_approval_binding(&target);
                                binding.owners.retire_centrally_settled(&target).await;
                            }
                            inner.on_session_closed(&target);
                        }
                    }
                },
            )
            .await;
        if started.is_err() {
            tracing::warn!(
                "Central session registration startup scan failed, retrying on link changes and sweeps"
            );
        }
    }
}
