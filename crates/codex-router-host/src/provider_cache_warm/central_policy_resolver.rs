#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Host adapter resolving authoritative Central prompt-cache keep-warm policy for a live session.
//!
//! Holds the provider operation store weakly and uses a hook-free `KeepWarmRuntimePolicyClient`,
//! so Host shutdown leaves zero retained references or cycles. Pins the registration check and
//! Central RPC submission to the exact same `RegisteredWorkLink`.
use std::{sync::Weak, time::Duration};

use collaboration_protocol::SessionRef;
use collaboration_runtime::provider_cache_warm::{
    ResolvedSessionWarmPolicy, WarmHarness, WarmPolicyLookup, WarmPolicyResolveFuture,
    WarmPolicyResolver, WarmSessionScope,
};
use provider_session_machines::cache_warm_policy::PolicyWarmCadence;
use switchboard_coordination_ports::{
    keep_warm_tools::{HarnessKind, KeepWarmPolicyWire},
    wake_tools::SessionId as LocalSessionId,
};
use switchboard_message_system::keep_warm_tool_port::KeepWarmRuntimePolicyClient;
use switchboard_session_store::{ProviderOperationStore, ProviderRegistrationRead};
use tokio::sync::Mutex;

const CENTRAL_KEEP_WARM_RESOLVE_BUDGET: Duration = Duration::from_secs(10);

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

fn cadence_from_wire(policy: KeepWarmPolicyWire) -> Option<PolicyWarmCadence> {
    match policy {
        KeepWarmPolicyWire::Disabled {} => None,
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            for_hours,
        } => Some(PolicyWarmCadence {
            every: Duration::from_secs(u64::from(every_minutes) * 60),
            keep_warm_for: Duration::from_secs(u64::from(for_hours) * 3600),
        }),
    }
}

impl WarmPolicyResolver for CentralKeepWarmPolicyResolver {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: WarmHarness,
    ) -> WarmPolicyResolveFuture<'a> {
        let expected_harness = match harness {
            WarmHarness::Claude => HarnessKind::Claude,
            WarmHarness::Codex => HarnessKind::Codex,
            WarmHarness::Cursor => HarnessKind::Cursor,
        };
        Box::pin(async move {
            let Some(store_arc) = self.store.upgrade() else {
                return WarmPolicyLookup::Unavailable { scope: None };
            };
            let Ok(local_session_id) =
                LocalSessionId::try_from(String::from(target.session_id.clone()))
            else {
                return WarmPolicyLookup::Unavailable { scope: None };
            };
            let Some(link) = self.client.registered_link() else {
                // Live work link is down: keep sealed bindings behind the live-link gate and
                // read only non-secret registration scope verified against persisted enrollment.
                let Some(enrollment) = self.client.current_local_enrollment().await else {
                    return WarmPolicyLookup::Unavailable { scope: None };
                };
                let scope_row = {
                    let mut store = store_arc.lock().await;
                    store
                        .lookup_registered_scope(&local_session_id)
                        .await
                        .ok()
                        .flatten()
                };
                let Some((stored_target, attachment, central_session_id)) = scope_row else {
                    return WarmPolicyLookup::Unavailable { scope: None };
                };
                if stored_target != target
                    || attachment.enrollment_id.as_str() != enrollment.enrollment_id.as_str()
                    || attachment.organization_id.as_str() != enrollment.organization_id.as_str()
                    || attachment.machine_id != enrollment.machine_id
                {
                    return WarmPolicyLookup::Unavailable { scope: None };
                }
                return WarmPolicyLookup::Unavailable {
                    scope: Some(WarmSessionScope {
                        organization_id: attachment.organization_id.as_str().to_owned(),
                        workspace_id: attachment.workspace_id.as_str().to_owned(),
                        machine_id: attachment.machine_id.as_str().to_owned(),
                        central_session_id: central_session_id.as_str().to_owned(),
                    }),
                };
            };
            let registration = {
                let mut store = store_arc.lock().await;
                store
                    .lookup_provider_registration(&local_session_id)
                    .await
                    .ok()
                    .flatten()
            };
            let Some(ProviderRegistrationRead::Readable(registered)) = registration else {
                return WarmPolicyLookup::Unavailable { scope: None };
            };
            if registered.target != target
                || registered.attachment.enrollment_id.as_str()
                    != link.enrollment().enrollment_id.as_str()
            {
                return WarmPolicyLookup::Unavailable { scope: None };
            }
            let local_scope = WarmSessionScope {
                organization_id: registered.attachment.organization_id.as_str().to_owned(),
                workspace_id: registered.attachment.workspace_id.as_str().to_owned(),
                machine_id: registered.attachment.machine_id.as_str().to_owned(),
                central_session_id: registered.binding.central_session_id.as_str().to_owned(),
            };
            let Ok(effective) = self
                .client
                .resolve_for_session_on(
                    &link,
                    registered.binding.central_session_id,
                    CENTRAL_KEEP_WARM_RESOLVE_BUDGET,
                )
                .await
            else {
                return WarmPolicyLookup::Unavailable {
                    scope: Some(local_scope),
                };
            };
            if effective.subject.harness != expected_harness
                || effective.subject.workspace_id.as_str()
                    != registered.attachment.workspace_id.as_str()
            {
                return WarmPolicyLookup::Unavailable {
                    scope: Some(local_scope),
                };
            }
            WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy {
                cadence: cadence_from_wire(effective.policy),
                scope: Some(WarmSessionScope {
                    organization_id: effective.subject.organization_id.as_str().to_owned(),
                    workspace_id: effective.subject.workspace_id.as_str().to_owned(),
                    machine_id: effective.subject.machine_id.as_str().to_owned(),
                    central_session_id: effective.subject.session_id.as_str().to_owned(),
                }),
            })
        })
    }
}

#[cfg(test)]
#[path = "central_policy_resolver_test.rs"]
mod tests;
