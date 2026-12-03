//! Compose the Mac registration owner and connect its retirement callback.

use super::ExternalProviderSupervisor;
use std::sync::Arc;
use switchboard_session_registration::{
    InvalidDefaultSessionWorkspace, ProviderSessionRegistration, WakeSessionProof,
};

impl ExternalProviderSupervisor {
    pub(crate) fn wake_session_proof(&self) -> WakeSessionProof {
        WakeSessionProof::new(Arc::downgrade(&self.inner.central_start_admission))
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
