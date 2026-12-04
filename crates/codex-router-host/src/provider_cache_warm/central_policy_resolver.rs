#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Host adapter resolving authoritative Central prompt-cache keep-warm policy for a live session.
//!
//! Holds the provider operation store weakly and uses a hook-free `KeepWarmRuntimePolicyClient`,
//! so Host shutdown leaves zero retained references or cycles. Pins the registration check and
//! Central RPC submission to the exact same `RegisteredWorkLink`.
use std::{future::Future, pin::Pin, sync::Weak, time::Duration};

use collaboration_protocol::SessionRef;
use switchboard_coordination_ports::{
    keep_warm_tools::{HarnessKind, KeepWarmPolicyWire},
    wake_tools::SessionId as LocalSessionId,
};
use switchboard_message_system::keep_warm_tool_port::KeepWarmRuntimePolicyClient;
use switchboard_session_store::{ProviderOperationStore, ProviderRegistrationRead};
use tokio::sync::Mutex;

const CENTRAL_KEEP_WARM_RESOLVE_BUDGET: Duration = Duration::from_secs(10);

pub(crate) type PolicyResolveFuture<'a> =
    Pin<Box<dyn Future<Output = Option<KeepWarmPolicyWire>> + Send + 'a>>;

/// Resolves the authoritative Central keep-warm policy for one session on this Mac.
/// Returns `None` when Central is unavailable or the session has no active registration.
pub(crate) trait KeepWarmPolicyResolver: Send + Sync + 'static {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: HarnessKind,
    ) -> PolicyResolveFuture<'a>;
}

/// Production resolver backed by `Weak<Mutex<ProviderOperationStore>>` + hook-free
/// `KeepWarmRuntimePolicyClient`, pinning read and RPC admission to one `RegisteredWorkLink`.
pub(crate) struct CentralKeepWarmPolicyResolver {
    client: KeepWarmRuntimePolicyClient,
    store: Weak<Mutex<ProviderOperationStore>>,
}

impl CentralKeepWarmPolicyResolver {
    pub(crate) fn new(
        client: KeepWarmRuntimePolicyClient,
        store: Weak<Mutex<ProviderOperationStore>>,
    ) -> Self {
        Self { client, store }
    }
}

impl KeepWarmPolicyResolver for CentralKeepWarmPolicyResolver {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        _harness: HarnessKind,
    ) -> PolicyResolveFuture<'a> {
        Box::pin(async move {
            let link = self.client.registered_link()?;
            let store_arc = self.store.upgrade()?;
            let local_session_id =
                LocalSessionId::try_from(String::from(target.session_id.clone())).ok()?;
            let registration = {
                let mut store = store_arc.lock().await;
                store
                    .lookup_provider_registration(&local_session_id)
                    .await
                    .ok()??
            };
            let ProviderRegistrationRead::Readable(registered) = registration else {
                return None;
            };
            if registered.target != target
                || registered.attachment.enrollment_id.as_str()
                    != link.enrollment().enrollment_id.as_str()
            {
                return None;
            }
            self.client
                .resolve_for_session_on(
                    &link,
                    registered.binding.central_session_id,
                    CENTRAL_KEEP_WARM_RESOLVE_BUDGET,
                )
                .await
                .ok()
                .map(|effective| effective.policy)
        })
    }
}

#[cfg(test)]
#[path = "central_policy_resolver_test.rs"]
mod tests;
