//! Compose the Mac registration owner and connect its retirement callback.

use super::HostSupervisor;
use super::harness_connection::HostApprovalAttachment;
use collaboration_protocol::SessionRef;
use std::sync::Arc;
use switchboard_approval_ports::{SessionBindingCustodyPort, SessionOwnerApprovalValues};
use switchboard_session_registration::{ApprovalSessionRecord, ProviderSessionRegistration};

#[cfg(any(test, feature = "test-support"))]
use switchboard_session_registration::WakeSessionProof;

impl HostSupervisor {
    pub(crate) fn registration_slot(
        &self,
    ) -> Arc<std::sync::OnceLock<ProviderSessionRegistration>> {
        Arc::clone(&self.services.central_start_admission)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn wake_session_proof(&self) -> WakeSessionProof {
        WakeSessionProof::new(Arc::downgrade(&self.services.central_start_admission))
    }

    pub(crate) fn approval_session_record(&self) -> ApprovalSessionRecord {
        ApprovalSessionRecord::new(Arc::downgrade(&self.services.central_start_admission))
    }

    /// Attaches composed Mac approval custody to every provider binding and session owner registry,
    /// isolating each provider endpoint's local session-binding table so identical provider session
    /// IDs across endpoints never collide.
    pub(crate) fn attach_approval_custody(
        self: &Arc<Self>,
        attachment: impl Into<HostApprovalAttachment>,
        session_binding_port: Arc<
            dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync,
        >,
        owner_values: Arc<SessionOwnerApprovalValues>,
    ) {
        let attachment = attachment.into();
        let clock = self.services.clock.clone();
        let supervisor = Arc::downgrade(self);
        let install =
            self.services
                .approvals
                .set(Arc::new(move |connection, owners| {
                    let endpoint_attachment = attachment.acp.for_endpoint(
                        Self::unanswered_ask_sink(std::sync::Weak::clone(&supervisor)),
                    );
                    let reg_attachment = endpoint_attachment.clone();
                    let ret_attachment = endpoint_attachment.clone();
                    // Hold a `Weak` back-reference to break the `owners <-> connection` ownership cycle
                    // so `SessionOwnerRegistry` and provider storage drop cleanly on runtime shutdown.
                    let close_connection = Arc::downgrade(connection);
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
                    owners.install_approval_binding_hook(Arc::new(
                        crate::session_authority_adapters::ApprovalHooks(hook),
                    ));
                    connection.attach_approval_custody(HostApprovalAttachment {
                        acp: endpoint_attachment,
                        claude_sdk: attachment.claude_sdk.clone(),
                    });
                }));
        if install.is_ok() {
            self.controller.install_approval_hooks()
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
        self.services.central_start_admission.get_or_init(|| {
            let workspace = Some(crate::router_settings::workspace_preferences(router_root));
            let registration = ProviderSessionRegistration::new(
                calls,
                custody,
                store,
                credentials,
                self.services.clock.clone(),
                workspace,
            );
            match self.services.owner_hub.session_log() {
                Some(log) => registration.with_session_header_recorder(Arc::new(
                    crate::session_authority_adapters::SessionLogHeaderAdapter(log.clone()),
                )),
                None => registration,
            }
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn start_central_registration_reconciliation(
        &self,
        status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    ) {
        self.start_registration_with_codex(status, |_| {}, |_| {})
            .await;
    }

    pub(crate) async fn start_registration_with_codex(
        &self,
        status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
        close_codex: impl Fn(&SessionRef) + Send + Sync + 'static,
        release_codex: impl Fn(&SessionRef) + Send + Sync + 'static,
    ) {
        let Some(registrar) = self.services.central_start_admission.get().cloned() else {
            return;
        };
        let release_codex = self
            .services
            .release_codex
            .get_or_init(|| Arc::new(release_codex))
            .clone();
        self.start_session_title_producer(&registrar);
        let retire = self.controller.retirement_callback();
        let disposed = self.controller.disposed_side_callback();
        let side_owner = registrar.clone();
        let close_reversible = self.controller.reversible_close_callback();
        let stopped = self.services.central_registration_stop.clone();
        let started = registrar
            .start_reconciliation_with_closes(
                status,
                stopped,
                &self.services.operation_tasks,
                |error| {
                    tracing::warn!(
                        error = ?error,
                        "startup registration snapshot retry failed; keeping reads withheld until next sweep"
                    );
                },
                move |target| {
                    close_codex(&target);
                    let check=side_owner.clone();
                    let normal=retire(target.clone());
                    let side=disposed(target.clone());
                    async move{
                        if check.side_disposed(&target).await {side.await;}else{normal.await;}
                    }
                },
                move |target| {
                    release_codex(&target);
                    close_reversible(target)
                },
                self.controller.reopen_callback(),
            )
            .await;
        if started.is_err() {
            tracing::warn!(
                "Central session registration startup scan failed, retrying on link changes and sweeps"
            );
        }
    }
}
