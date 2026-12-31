#![forbid(unsafe_code)]
//! Composes, per enrolled machine, the notice and wake ports that push inbox activity
//! into a running session: managed ACP, then Codex app-server, then Claude Code peer.

use std::sync::Arc;

use claude_code_peer_messaging::{ClaudeCodePeerSocket, ClaudeCodeSessionRegistry};
use collaboration_protocol::{EndpointRef, MachineLabel};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::message_tools::MachineId;
use switchboard_message_custody::{
    handover_notice::ManagedNoticePort, wake_handover::WakeDeliveryPort,
};
use switchboard_message_system::wake_tool_port::LocalSessionProofProvider;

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

/// The Codex and Claude Code routes the Host's message router already serves, shared
/// with push delivery so both write through the same owners.
#[derive(Clone)]
pub(crate) struct HostTextRoutes {
    pub(crate) codex_route: Arc<collaboration_runtime::CodexAppServerDeliveryRoute>,
    pub(crate) codex_endpoint: EndpointRef,
    pub(crate) claude_peer_socket: Arc<ClaudeCodePeerSocket>,
}

pub(crate) struct HostPushDelivery {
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
    fn sleeping_loader(
        &self,
    ) -> Option<crate::external_provider_supervisor::SleepingSessionLoader> {
        Some(crate::external_provider_supervisor::SleepingSessionLoader {
            credentials: self.credentials.clone(),
            store: self.provider_store.clone()?,
            ownership: self.ownership.clone()?,
        })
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
                Arc::new(CodexAppServerNoticeAdapter::new(
                    self.codex_route(),
                    self.routes.codex_endpoint.clone(),
                    machine.clone(),
                    self.clock.clone(),
                )),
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
        Arc::new(
            CompositeWakeDeliveryPort::new(
                machine.clone(),
                self.proof_provider.clone(),
                self.directory.clone(),
                WakeDeliveryTiers {
                    managed_acp,
                    codex_app_server: Arc::new(CodexAppServerWakeAdapter::new(
                        self.codex_route(),
                        self.routes.codex_endpoint.clone(),
                        machine.clone(),
                        self.machine_label.clone(),
                        self.clock.clone(),
                    )),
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
            .with_fallback(self.fallback.clone()),
        )
    }

    pub(crate) fn codex_route(&self) -> Arc<dyn CodexHostTextRoute> {
        self.routes.codex_route.clone()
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
