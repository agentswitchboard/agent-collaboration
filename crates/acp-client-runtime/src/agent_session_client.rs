//! ACP provider process admission and connection lifetime.

mod external_approval_dispatch;
mod managed_refusal_reason;
mod permission_answer_without_person;
use crate::approval_turn_cancellation::AcpApprovalConnection;
#[cfg(feature = "test-support")]
pub use permission_answer_without_person::router_mcp_tool_allowance_for_test;
mod ephemeral_side_question;
pub use ephemeral_side_question::EphemeralForkCustody;
mod provider_auth_status_update;
mod provider_client_initialization;
mod provider_client_operations;
mod provider_connection_task;
mod provider_extension_question;
mod provider_form_elicitation;
mod provider_initialize_request;
mod provider_lifecycle_requests;
mod provider_model_discovery;
mod provider_request_fallback;
mod provider_transport;
use crate::ProviderCapabilityReport;
use crate::approval_turn_cancellation::{ActiveApprovalContext, OwnerApprovalBindings};
pub(crate) use crate::provider_acp_error_mapping::acp_operation_error;
#[cfg(feature = "test-observation")]
pub(crate) use crate::provider_client_contract::sanitized_acp_error;
#[cfg(feature = "test-observation")]
pub(crate) use crate::provider_client_contract::sanitized_initialization_error;
pub use crate::provider_client_contract::{
    ExternalProviderAdmission, ExternalProviderApprovalRefusalReason,
    ExternalProviderCreatedSession, ExternalProviderLaunch, ExternalProviderPromptOutcome,
    ExternalProviderRuntimeError, ProviderErrorCorrelationId, ProviderSessionSummary,
};
#[cfg(any(test, feature = "test-observation"))]
pub use crate::provider_client_contract::{
    ExternalProviderApprovalRefusalWarning, ExternalProviderPermissionObservation,
    ExternalProviderPermissionOutcome, ExternalProviderToolCall, ExternalProviderToolOutcome,
};
pub(crate) use crate::provider_frame_observation::ProviderFrameObservation;
#[cfg(any(test, feature = "test-observation"))]
pub(crate) use crate::provider_frame_observation::frame_limit_exceeded_count_for_test;
use crate::{AcpRequestPayloads, AcpRequestPolicy, SessionEventSink};
use agent_client_protocol::{Client, Lines};
use external_approval_dispatch::{PermissionDispatchState, handle_incoming_permission_request};
use provider_auth_status_update::ProviderAuthStatusHandler;
use provider_extension_question::ProviderExtensionQuestionHandler;
use provider_form_elicitation::ProviderFormElicitationHandler;
use provider_initialize_request::initialize_provider_connection;
use provider_request_fallback::{ProviderRequestFallback, ProviderRequestSessionGuard};
use std::collections::HashMap;
use std::path::PathBuf;
#[cfg(any(test, feature = "test-observation"))]
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) use switchboard_session_payloads::session_client::MAX_ACP_FRAME_BYTES;

enum ProviderCommand {
    SideQuestion(Box<ephemeral_side_question::SideQuestion>),
    Fork(
        Box<switchboard_harness_contracts::ForkOpening>,
        tokio::sync::oneshot::Sender<switchboard_harness_contracts::ForkReply>,
    ),
    Discard(String, tokio::sync::oneshot::Sender<()>),
    DeleteSession(String, tokio::sync::oneshot::Sender<bool>),
    List {
        cwd: Option<PathBuf>,
        reply: tokio::sync::oneshot::Sender<
            Result<Vec<ProviderSessionSummary>, ExternalProviderRuntimeError>,
        >,
    },
}
/// Owns the provider process and ACP connection independently of caller tasks.
pub struct AgentSessionClient<P: AcpRequestPayloads> {
    process: Option<(u32, std::path::PathBuf)>,
    admission: ExternalProviderAdmission,
    base_capabilities: ProviderCapabilityReport,
    auth_status: Arc<tokio::sync::RwLock<session_event_model::ProviderAuthStatus>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    shutdown: CancellationToken,
    /// Cancelled when this client stops locally or its connection task ends.
    retirement: CancellationToken,
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    #[cfg(feature = "test-observation")]
    connection_settled: CancellationToken,
    #[cfg(feature = "test-observation")]
    connection_drain_started: CancellationToken,
    #[cfg(feature = "test-observation")]
    provider_reaping_finished: CancellationToken,
    shutdown_failed: Arc<std::sync::atomic::AtomicBool>,
    frame_observation: Arc<ProviderFrameObservation>,
    commands: tokio::sync::mpsc::Sender<ProviderCommand>,
    owner_wire: Arc<crate::owner_wire::OwnerAcpWire>,
    provider_behavior: Arc<dyn crate::ProviderBehavior>,
    #[cfg(any(test, feature = "test-observation"))]
    permission_request_count: Arc<AtomicU64>,
    #[cfg(any(test, feature = "test-observation"))]
    permission_outcome: Arc<std::sync::atomic::AtomicU8>,
    #[cfg(any(test, feature = "test-support"))]
    malformed_approval_observer: external_approval_dispatch::MalformedApprovalObserver<P>,
    _event_sink: Arc<dyn SessionEventSink>,
    approval_bindings: OwnerApprovalBindings<P>,
    permission_refusal_reasons:
        Arc<std::sync::Mutex<HashMap<P::OperationId, ExternalProviderApprovalRefusalReason>>>,
    endpoint_id: Arc<tokio::sync::RwLock<Option<String>>>,
    #[cfg(any(test, feature = "test-observation"))]
    approval_refusal_warnings: Arc<std::sync::Mutex<Vec<ExternalProviderApprovalRefusalWarning>>>,
    #[cfg(any(test, feature = "test-observation"))]
    test_tool_calls: Arc<std::sync::Mutex<Vec<ExternalProviderToolCall>>>,
}

impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    #[expect(
        clippy::too_many_arguments,
        reason = "Passes the ACP connection inputs to the transport initializer."
    )]
    async fn initialize_with_timeout_and_mcp_servers(
        launch: ExternalProviderLaunch,
        model_picker: crate::ProviderModelPicker,
        initialize_timeout: Duration,
        configured_mcp_servers: crate::mcp_http_server::RouterMcpServers,
        request_policy: Arc<AcpRequestPolicy<P>>,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, ExternalProviderRuntimeError> {
        let transport = provider_transport::ProviderTransport::spawn(&launch)?;
        let pid = match &transport.lifetime {
            provider_transport::ProviderLifetime::Process(child) => child.id(),
            #[cfg(feature = "test-support")]
            provider_transport::ProviderLifetime::InProcess(_) => {
                return Err(ExternalProviderRuntimeError::Launch(
                    "expected process".into(),
                ));
            }
        };
        let mut client = Self::initialize_over_transport(
            transport,
            launch.persistence_target,
            model_picker,
            initialize_timeout,
            configured_mcp_servers,
            request_policy,
            event_sink,
            behavior,
            clock,
        )
        .await?;
        client.process = Some((pid, launch.executable));
        Ok(client)
    }

    pub fn live_process(&self) -> Option<(u32, std::path::PathBuf)> {
        if self.retirement.is_cancelled() {
            return None;
        }
        self.process.clone()
    }

    #[cfg(feature = "test-support")]
    pub fn policy_operation_id(&self, context: &P::Context) -> P::OperationId {
        self.approval_bindings.policy_operation_id(context)
    }

    #[cfg(feature = "test-support")]
    pub fn observe_malformed_approval_offers(
        &self,
        observer: external_approval_dispatch::MalformedApprovalCallback<P::Context>,
    ) {
        match self.malformed_approval_observer.lock() {
            Ok(mut current) => *current = Some(observer),
            Err(poisoned) => *poisoned.into_inner() = Some(observer),
        }
    }

    /// The stop request and owned connection task exit, observed independently.
    #[must_use]
    #[cfg(feature = "test-observation")]
    pub fn connection_fixture_signals(&self) -> (CancellationToken, CancellationToken) {
        (self.shutdown.clone(), self.connection_settled.clone())
    }

    /// Signals that the connection has stopped serving and is about to join callbacks.
    #[must_use]
    #[cfg(feature = "test-observation")]
    pub fn connection_drain_started_for_test(&self) -> CancellationToken {
        self.connection_drain_started.clone()
    }

    /// Observes the process lifetime decision before the connection drains stderr.
    #[must_use]
    #[cfg(feature = "test-observation")]
    pub fn provider_reaping_finished_for_test(&self) -> CancellationToken {
        self.provider_reaping_finished.clone()
    }

    #[must_use]
    pub fn owner_approval_bindings(&self) -> OwnerApprovalBindings<P> {
        self.approval_bindings.clone()
    }

    pub fn attach_approval_custody(
        &self,
        attachment: crate::approval_bridge::AcpApprovalCustodyAttachment,
    ) {
        self.approval_bindings.attach_approval_custody(
            attachment,
            crate::approval_bridge::NoAnswerCarriers::of(self.provider_behavior.as_ref()),
        );
    }

    #[must_use]
    pub fn owner_wire(&self) -> Arc<crate::owner_wire::OwnerAcpWire> {
        Arc::clone(&self.owner_wire)
    }

    #[must_use]
    pub fn runtime_clock(&self) -> Arc<dyn router_clock::RuntimeClock> {
        Arc::clone(&self.clock)
    }

    pub fn can_reuse_setting_confirmation(
        &self,
        kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        self.provider_behavior.can_reuse_setting_confirmation(kind)
    }

    pub fn prepare_owner_prompt(
        &self,
        input: crate::ProviderTurnInput,
        capabilities: &ProviderCapabilityReport,
    ) -> Result<session_event_model::PreparedPrompt, ExternalProviderRuntimeError> {
        use crate::provider_prompt_content::validate_prompt_content;
        use session_event_model::PreparedPrompt;
        let prepared = match input {
            crate::ProviderTurnInput::Prompt(submission) => {
                let submitted_text = submission.submitted_text();
                let selected_skills = submission.selected.clone();
                let blocks = self.provider_behavior.prepare(submission)?;
                PreparedPrompt::Input {
                    blocks: blocks.into(),
                    submitted_text,
                    selected_skills,
                }
            }
            crate::ProviderTurnInput::Compact => match self.provider_behavior.compact()? {
                crate::PreparedCompact::Prompt(blocks) => PreparedPrompt::Compaction {
                    blocks: blocks.into(),
                },
            },
        };
        validate_prompt_content(prepared.as_harness_content().blocks(), capabilities)?;
        Ok(prepared)
    }
}

impl<P: AcpRequestPayloads> std::fmt::Debug for AgentSessionClient<P> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentSessionClient")
            .field("admission", &self.admission)
            .finish_non_exhaustive()
    }
}

impl<P: AcpRequestPayloads> Drop for AgentSessionClient<P> {
    fn drop(&mut self) {
        self.retirement.cancel();
        self.shutdown.cancel();
    }
}
