#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Host adapter resolving authoritative Central prompt-cache keep-warm policy for a live session.
//!
//! Holds the provider operation store weakly and uses a hook-free `KeepWarmRuntimePolicyClient`,
//! so Host shutdown leaves zero retained references or cycles. Pins the registration check and
//! Central RPC submission to the exact same `RegisteredWorkLink`, and names on the wire the
//! model the runtime asked about.
use std::{sync::Weak, time::Duration};

use collaboration_protocol::SessionRef;
use collaboration_runtime::provider_cache_warm::{
    ResolvedSessionWarmPolicy, TerminalWarmPolicyLookup, WarmHarness, WarmPolicyLookup,
    WarmPolicyResolveFuture, WarmPolicyResolver, WarmSessionScope,
};
use provider_session_machines::{
    cache_warm_policy::PolicyWarmCadence, session_setting_machine::SettingValueId,
};
use switchboard_coordination_ports::{
    keep_warm_tools::{HarnessKind, KeepWarmPolicyWire},
    wake_tools::SessionId as LocalSessionId,
};
use switchboard_message_system::keep_warm_tool_port::KeepWarmRuntimePolicyClient;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderRegistrationRead;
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

    pub(super) fn terminal_changes(
        &self,
    ) -> futures_util::stream::BoxStream<
        'static,
        Option<collaboration_runtime::provider_cache_warm::WarmChangeScope>,
    > {
        use futures_util::StreamExt as _;
        Box::pin(self.client.terminal_changes().map(|()| None))
    }

    pub(super) async fn terminal_policy(
        &self,
        lookup: &dyn switchboard_message_system::keep_warm_tool_port::LocalToCentralSessionLookup,
        session: &str,
    ) -> TerminalWarmPolicyLookup {
        let Some(link) = self.client.registered_link() else {
            return TerminalWarmPolicyLookup::Unavailable;
        };
        let Ok(session_id) = session.to_owned().try_into() else {
            return TerminalWarmPolicyLookup::Unavailable;
        };
        let address = workspace_ids::SessionRef {
            machine_id: link.enrollment().machine_id.clone(),
            session_id,
        };
        let Ok(Some(id)) = lookup.central_id(&address, &link).await else {
            return TerminalWarmPolicyLookup::Unavailable;
        };
        let Ok(effective) = self
            .client
            .resolve_for_session_on(&link, id.clone(), None, CENTRAL_KEEP_WARM_RESOLVE_BUDGET)
            .await
        else {
            return TerminalWarmPolicyLookup::Unavailable;
        };
        if effective.subject.harness != HarnessKind::Claude
            || effective.subject.session_id != id
            || self.client.registered_link().as_ref() != Some(&link)
        {
            return TerminalWarmPolicyLookup::Unavailable;
        }
        TerminalWarmPolicyLookup::Resolved(cadence_from_wire(effective.policy))
    }

    /// Reads non-secret registration scope metadata verified against the persisted active local
    /// enrollment while keeping sealed session bindings strictly behind the live-link read gate.
    async fn offline_verified_scope(
        &self,
        store_arc: &Mutex<ProviderOperationStore>,
        local_session_id: &LocalSessionId,
        target: &SessionRef,
    ) -> Option<WarmSessionScope> {
        let enrollment = self.client.current_local_enrollment().await?;
        let (stored_target, attachment, central_session_id) = {
            let mut store = store_arc.lock().await;
            store
                .lookup_registered_scope(local_session_id)
                .await
                .ok()
                .flatten()?
        };
        if &stored_target != target
            || attachment.enrollment_id.as_str() != enrollment.enrollment_id.as_str()
            || attachment.organization_id.as_str() != enrollment.organization_id.as_str()
            || attachment.machine_id != enrollment.machine_id
        {
            return None;
        }
        Some(WarmSessionScope {
            organization_id: attachment.organization_id.as_str().to_owned(),
            workspace_id: attachment.workspace_id.as_str().to_owned(),
            machine_id: attachment.machine_id.as_str().to_owned(),
            central_session_id: central_session_id.as_str().to_owned(),
        })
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
    fn changes(
        &self,
    ) -> Option<
        futures_util::stream::BoxStream<
            'static,
            Option<collaboration_runtime::provider_cache_warm::WarmChangeScope>,
        >,
    > {
        use collaboration_runtime::provider_cache_warm::WarmChangeScope;
        use futures_util::StreamExt as _;
        Some(Box::pin(self.client.changes().map(|change| {
            change
                .session_id
                .map(|id| WarmChangeScope::Session(id.as_str().to_owned()))
                .or_else(|| {
                    change
                        .workspace_id
                        .map(|id| WarmChangeScope::Workspace(id.as_str().to_owned()))
                })
        })))
    }

    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: WarmHarness,
        confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a> {
        let model = confirmed_model.as_ref().and_then(super::wire_model);
        let expected_harness = match harness {
            WarmHarness::Claude => HarnessKind::Claude,
            WarmHarness::Codex => HarnessKind::Codex,
            WarmHarness::Cursor => HarnessKind::Cursor,
            WarmHarness::Antigravity => HarnessKind::Antigravity,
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
                let scope = self
                    .offline_verified_scope(&store_arc, &local_session_id, &target)
                    .await;
                return WarmPolicyLookup::Unavailable { scope };
            };
            let registration = {
                let mut store = store_arc.lock().await;
                store
                    .lookup_provider_registration(&local_session_id)
                    .await
                    .ok()
                    .flatten()
            };
            let registered = match registration {
                Some(ProviderRegistrationRead::Readable(registered)) => registered,
                Some(ProviderRegistrationRead::Withheld(_))
                    if self.client.registered_link().is_none() =>
                {
                    // The live work link dropped while waiting for SQLite; fall back to the
                    // enrollment-verified non-secret scope path so unrelated sessions stay exact.
                    let scope = self
                        .offline_verified_scope(&store_arc, &local_session_id, &target)
                        .await;
                    return WarmPolicyLookup::Unavailable { scope };
                }
                Some(ProviderRegistrationRead::Withheld(_)) | None => {
                    return WarmPolicyLookup::Unavailable { scope: None };
                }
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
                    model,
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
