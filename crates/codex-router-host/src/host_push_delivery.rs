#![forbid(unsafe_code)]
//! Composes, per enrolled machine, the notice and wake ports that push inbox activity
//! into a running session: managed ACP, then Codex app-server, then Claude Code peer.

use std::sync::Arc;

use claude_code_peer_messaging::{ClaudeCodePeerSocket, ClaudeCodeSessionRegistry};
use collaboration_protocol::{EndpointRef, MachineLabel, SessionRef};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::message_tools::MachineId;
use switchboard_message_custody::{
    handover_notice::ManagedNoticePort, wake_handover::WakeDeliveryPort,
};
use switchboard_message_system::wake_tool_port::LocalSessionProofProvider;
use workspace_ids::SessionRef as MailSessionRef;

use crate::{
    ExternalProviderSupervisor, ManagedAcpNoticeAdapter,
    claude_peer_notice_delivery::{
        ClaudePeerNoticeAdapter, ClaudePeerTerminals, ClaudePeerWakeAdapter,
    },
    codex_app_server_notice_delivery::{
        CodexAppServerNoticeAdapter, CodexAppServerWakeAdapter, CodexHostTextRoute,
    },
    composite_notice_delivery::CompositeManagedNoticePort,
    composite_wake_delivery::{CompositeWakeDeliveryPort, WakeDeliveryTiers},
    external_provider_supervisor::NoticeCredentials,
    saved_session_program::lookup_saved_program,
};

use crate::provider_acp_session_loading::{
    ProviderSessionLoadOutcome, ensure_provider_session_loaded, saved_session_desired_state,
};
use futures_util::future::BoxFuture;
use switchboard_harness_controller::external_provider_supervisor::sleeping_recipient::{
    LocalRecipient, LookupFailed, SleepingRecipientPort,
};
use switchboard_session_store_contracts::SessionDesiredState;

#[derive(Clone)]
pub(crate) struct SleepingPorts {
    pub(crate) supervisor: Arc<ExternalProviderSupervisor>,
    pub(crate) credentials: NoticeCredentials,
    pub(crate) ownership: Arc<dyn crate::LiveSessionOwnershipCheck>,
    pub(crate) store:
        std::sync::Weak<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
}

impl SleepingRecipientPort for SleepingPorts {
    fn lookup<'a>(
        &'a self,
        session: &'a MailSessionRef,
    ) -> BoxFuture<'a, Result<Option<LocalRecipient>, LookupFailed>> {
        Box::pin(async move {
            let Some(credentials) = self.credentials.get() else {
                return Ok(None);
            };
            let row = credentials
                .lock()
                .await
                .lookup_session_credential_by_agent_session_id(&session.session_id)
                .await
                .map_err(|_| LookupFailed)?;
            row.map(|row| {
                Ok(LocalRecipient {
                    machine: row.machine_id,
                    target: SessionRef {
                        endpoint: collaboration_protocol::EndpointRef {
                            service_id: row
                                .endpoint_service_id
                                .try_into()
                                .map_err(|_| LookupFailed)?,
                            endpoint_id: row.endpoint_id.try_into().map_err(|_| LookupFailed)?,
                        },
                        session_id: row
                            .agent_session_id
                            .as_str()
                            .to_owned()
                            .try_into()
                            .map_err(|_| LookupFailed)?,
                    },
                })
            })
            .transpose()
        })
    }
    fn desired_state<'a>(
        &'a self,
        session: &'a MailSessionRef,
    ) -> BoxFuture<'a, Result<Option<SessionDesiredState>, LookupFailed>> {
        Box::pin(async move {
            let store = self.store.upgrade().ok_or(LookupFailed)?;
            saved_session_desired_state(&self.supervisor, &store, session.session_id.as_str())
                .await
                .map_err(|_| LookupFailed)
        })
    }
    fn load<'a>(&'a self, target: &'a SessionRef) -> BoxFuture<'a, ProviderSessionLoadOutcome> {
        Box::pin(async move {
            let Some(store) = self.store.upgrade() else {
                return switchboard_harness_controller::external_provider_supervisor::load_session::unavailable("The session store is unavailable. Try again.");
            };
            ensure_provider_session_loaded(
                &self.supervisor,
                &store,
                self.ownership.as_ref(),
                target,
                collaboration_contracts::LoadPolicy::MayLoad,
            )
            .await
        })
    }
}

/// The Codex and Claude Code routes the Host's message router already serves, shared
/// with push delivery so both write through the same owners.
#[derive(Clone)]
pub(crate) struct HostTextRoutes {
    pub(crate) codex_route: Arc<collaboration_runtime::CodexAppServerDeliveryRoute>,
    pub(crate) codex_endpoint: EndpointRef,
    pub(crate) claude_peer_socket: Arc<ClaudeCodePeerSocket>,
}

pub(crate) struct HostPushDelivery {
    pub(crate) rex: Option<switchboard_rex_delivery::registrar::RexServices>,
    pub(crate) credentials: NoticeCredentials,
    pub(crate) endpoints: Arc<dyn switchboard_message_custody::handover_notice::AdmittedEndpoint>,
    pub(crate) fallback:
        Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    pub(crate) provider_supervisor: Option<Arc<ExternalProviderSupervisor>>,
    pub(crate) provider_store: Option<
        std::sync::Weak<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    >,
    pub(crate) ownership: Option<Arc<dyn crate::LiveSessionOwnershipCheck>>,
    pub(crate) routes: HostTextRoutes,
    pub(crate) claude_sessions: Arc<ClaudeCodeSessionRegistry>,
    pub(crate) machine_label: MachineLabel,
    pub(crate) proof_provider: Arc<dyn LocalSessionProofProvider>,
    pub(crate) directory:
        Arc<dyn switchboard_message_custody::recipient_sessions::RecipientSessionDirectory>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) helper_turn_notifier:
        Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
}

impl HostPushDelivery {
    fn sleeping_loader(&self) -> Option<Arc<dyn SleepingRecipientPort>> {
        Some(Arc::new(SleepingPorts {
            supervisor: self.provider_supervisor.clone()?,
            credentials: self.credentials.clone(),
            store: self.provider_store.clone()?,
            ownership: self.ownership.clone()?,
        }))
    }

    fn codex_adapter(&self, machine: &MachineId) -> CodexAppServerNoticeAdapter {
        CodexAppServerNoticeAdapter::new(
            self.codex_route(),
            self.routes.codex_endpoint.clone(),
            machine.clone(),
            self.clock.clone(),
        )
    }
    pub(crate) fn notice_port(&self, machine: &MachineId) -> Arc<dyn ManagedNoticePort> {
        let managed_acp = self.provider_supervisor.as_ref().map(|supervisor| {
            Arc::new(
                ManagedAcpNoticeAdapter::new(supervisor.clone(), machine.clone())
                    .with_loader(self.sleeping_loader())
                    .with_helper_turn_notifier(self.helper_turn_notifier.clone()),
            ) as Arc<dyn ManagedNoticePort>
        });
        Arc::new(
            CompositeManagedNoticePort::new(
                managed_acp,
                Arc::new(self.codex_adapter(machine)),
                Arc::new(ClaudePeerNoticeAdapter::new(self.claude_terminals(machine))),
            )
            .with_saved_program(lookup_saved_program(self.credentials.clone()))
            .with_endpoints(self.endpoints.clone())
            .with_fallback(self.fallback.clone()),
        )
    }

    pub(crate) fn wake_port(&self, machine: &MachineId) -> Arc<dyn WakeDeliveryPort> {
        let managed_acp = self.provider_supervisor.as_ref().map(|supervisor| {
            supervisor.wake_tier_with_loader(
                machine.clone(),
                self.machine_label.clone(),
                self.sleeping_loader(),
            )
        });
        let mut port = CompositeWakeDeliveryPort::new(
            machine.clone(),
            self.proof_provider.clone(),
            self.directory.clone(),
            WakeDeliveryTiers {
                managed_acp,
                codex_app_server: Arc::new(CodexAppServerWakeAdapter {
                    codex: self.codex_adapter(machine),
                    label: self.machine_label.clone(),
                }),
                claude_peer: Arc::new(
                    ClaudePeerWakeAdapter::new(
                        self.claude_terminals(machine),
                        self.machine_label.clone(),
                    )
                    .with_rex(self.fallback.is_some()),
                ),
            },
        )
        .with_saved_program(lookup_saved_program(self.credentials.clone()))
        .with_fallback(self.fallback.clone());
        port.rescan = Some(self.routes.codex_route.wake_rescan());
        Arc::new(port)
    }

    pub(crate) fn codex_route(&self) -> Arc<dyn CodexHostTextRoute> {
        Arc::new(crate::codex_app_server_notice_delivery::GuardedCodexRoute {
            route: self.routes.codex_route.clone(),
            directory: self.directory.clone(),
            rex: self.rex.clone(),
        })
    }

    pub(crate) fn claude_terminals(&self, machine: &MachineId) -> ClaudePeerTerminals {
        ClaudePeerTerminals {
            machine: machine.clone(),
            registry: self.claude_sessions.clone(),
            writer: self.routes.claude_peer_socket.clone(),
            clock: self.clock.clone(),
        }
    }
}

#[cfg(test)]
#[path = "host_push_delivery_test.rs"]
mod tests;
