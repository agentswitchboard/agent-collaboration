#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Resolves D99 effective prompt-cache keep-warm policy from Central for a live session.
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use collaboration_protocol::SessionRef;
use switchboard_coordination_ports::{
    keep_warm_tools::{HarnessKind, KeepWarmPolicyWire, KeepWarmSubjectWire, OrganizationId},
    wake_tools::SessionId as LocalSessionId,
};
use switchboard_message_system::keep_warm_tool_port::KeepWarmCoordinator;
use switchboard_session_store::{ProviderOperationStore, ProviderRegistrationRead};
use tokio::sync::Mutex;

const CENTRAL_KEEP_WARM_RESOLVE_BUDGET: Duration = Duration::from_secs(10);

pub(crate) type PolicyResolveFuture<'a> =
    Pin<Box<dyn Future<Output = Option<KeepWarmPolicyWire>> + Send + 'a>>;

/// Resolves the authoritative D99 keep-warm policy for one session on this Mac.
/// Returns `None` when Central is unavailable or the session has no Central registration yet.
pub(crate) trait KeepWarmPolicyResolver: Send + Sync + 'static {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: HarnessKind,
    ) -> PolicyResolveFuture<'a>;
}

/// Production D99 resolver backed by `ProviderOperationStore` + `KeepWarmCoordinator`.
pub(crate) struct CentralKeepWarmPolicyResolver {
    coordinator: KeepWarmCoordinator,
    store: Arc<Mutex<ProviderOperationStore>>,
}

impl CentralKeepWarmPolicyResolver {
    pub(crate) fn new(
        coordinator: KeepWarmCoordinator,
        store: Arc<Mutex<ProviderOperationStore>>,
    ) -> Self {
        Self { coordinator, store }
    }
}

impl KeepWarmPolicyResolver for CentralKeepWarmPolicyResolver {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: HarnessKind,
    ) -> PolicyResolveFuture<'a> {
        Box::pin(async move {
            let local_session_id =
                LocalSessionId::try_from(String::from(target.session_id.clone())).ok()?;
            let registration = {
                let mut store = self.store.lock().await;
                store
                    .lookup_provider_registration(&local_session_id)
                    .await
                    .ok()??
            };
            let ProviderRegistrationRead::Readable(registered) = registration else {
                return None;
            };
            if registered.target != target {
                return None;
            }
            let organization =
                OrganizationId::try_from(registered.attachment.organization_id.as_str().to_owned())
                    .ok()?;
            let subject = KeepWarmSubjectWire {
                organization,
                workspace: registered.attachment.workspace_id,
                machine: registered.attachment.machine_id,
                session: registered.binding.central_session_id,
                harness,
            };
            self.coordinator
                .resolve_effective(subject, CENTRAL_KEEP_WARM_RESOLVE_BUDGET)
                .await
                .ok()
                .map(|effective| effective.policy)
        })
    }
}

#[cfg(test)]
#[path = "central_policy_resolver_test.rs"]
mod tests;
