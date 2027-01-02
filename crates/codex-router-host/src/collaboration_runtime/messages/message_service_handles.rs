use super::{
    ApprovalOperations, Arc, InteractiveSessionAdmissionService, KeepWarmOperations,
    LinkToolOperations, MessageOperations, MessageSystem, PathBuf, ScheduleOperations,
    ScheduleRunExecutionPort, SessionAdmissionPushWake, TerminalClaudeWarmCoordinator,
    WakeOperations,
};
pub(in super::super) struct HostMessageInventory {
    pub(in super::super) native_prompts: collaboration_runtime::NativeScheduledPromptRunner,
    pub(in super::super) codex_create_adapter:
        Option<Arc<super::super::managed_codex_composition::CodexCreateAdapter>>,
    pub(in super::super) harness_accounts_v2: bool,
    pub(in super::super) proxy_claude: bool,
    pub(in super::super) codex_home: PathBuf,
    pub(in super::super) registration: super::super::managed_codex_composition::RegistrationSlot,
    pub(in super::super) unmaterialized_threads:
        Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    pub(in super::super) native_gate: collaboration_runtime::NativeGenerationGate,
    pub(in super::super) service_id: collaboration_protocol::UuidIdentity,
    pub(in super::super) machine_label: collaboration_protocol::MachineLabel,
    pub(in super::super) provider_store:
        Option<Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>>,
    pub(in super::super) schedule_executor: Arc<dyn ScheduleRunExecutionPort>,
    pub(in super::super) provider_supervisor: Option<Arc<crate::ExternalProviderSupervisor>>,
    pub(in super::super) provider_cache_warms:
        Vec<Arc<crate::provider_cache_warm::ProviderCacheWarm>>,
    pub(in super::super) claude_code_sessions:
        Arc<claude_code_peer_messaging::ClaudeCodeSessionRegistry>,
    pub(in super::super) host_text_routes: crate::host_push_delivery::HostTextRoutes,
    pub(in super::super) antigravity_conversations_directory: Option<PathBuf>,
    pub(in super::super) codex_bearers: Arc<collaboration_service::CodexSessionBearerCustody>,
    pub(in super::super) mcp_tokens: Arc<collaboration_service::SessionMcpTokenRegistry>,
    /// The Router's one session-log writer, shared with provider startup.
    pub(in super::super) session_log: Arc<switchboard_session_events::SessionLogWriter>,
    /// The owner of approval custody's log effects, drained before the writer stops.
    pub(in super::super) approval_log_effects: super::super::approval_startup::ApprovalLogEffects,
    /// The resolved owner the session read tools answer saved loads for.
    pub(in super::super) owner_human_id: Option<message_board::HumanId>,
    /// The hub every provider session publishes to; the command owner asks it for places.
    pub(in super::super) provider_hub:
        Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
    pub(in super::super) provider_delivery: Option<Arc<crate::ProviderAcpDeliveryRoute>>,
    /// Non-blocking handle and inbox for helper turn-ended notices (T-0286).
    pub(in super::super) helper_turn_notifier:
        collaboration_runtime::helper_turn_notifier::HelperTurnNotifier,
    pub(in super::super) helper_turn_inbox:
        collaboration_runtime::helper_turn_notifier::HelperTurnNotifierInbox,
    /// Open turns closed by startup repair before any session owner attached.
    pub(in super::super) repaired_turns: Vec<switchboard_session_events::RepairedTurn>,
    /// Stops the command owner's title publisher and turn-end watches.
    pub(in super::super) shutdown: tokio_util::sync::CancellationToken,
}

/// The services `start_message_services` composes for the collaboration application.
#[derive(Default)]
pub(in super::super) struct HostMessageServices {
    pub(in super::super) account_machine: Option<workspace_ids::MachineId>,
    pub(in super::super) account_credentials:
        crate::external_provider_supervisor::NoticeCredentials,
    pub(in super::super) account_messages:
        Option<crate::account_exhaustion_notice_bridge::MessageUnitExhaustionDelivery>,
    pub(in super::super) helper_turn_notifier:
        Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
    pub(in super::super) terminal_warm: Option<TerminalClaudeWarmCoordinator>,
    pub(in super::super) restart_recovery: Option<futures_util::future::BoxFuture<'static, ()>>,
    pub(in super::super) helper_turn_task: Option<tokio::task::JoinHandle<()>>,
    pub(in super::super) rex_binding: Option<crate::rex_composition::RexHostBinding>,
    pub(in super::super) broker: Option<super::super::broker_composition::BrokerServing>,
    pub(in super::super) system: Option<MessageSystem>,
    pub(in super::super) messages: MessageOperations,
    pub(in super::super) link_tools: LinkToolOperations,
    pub(in super::super) wakes: WakeOperations,
    pub(in super::super) schedules: ScheduleOperations,
    pub(in super::super) keep_warm: KeepWarmOperations,
    pub(in super::super) approvals: ApprovalOperations,
    pub(in super::super) interactive_admission: Option<Arc<InteractiveSessionAdmissionService>>,
    pub(in super::super) session_admission_push_wake: Option<Arc<SessionAdmissionPushWake>>,
    /// The session read tools, when this Mac is enrolled at Host start (`mac-cutover/DEL-15`).
    pub(in super::super) session_read: Option<collaboration_mcp::SessionReadServing>,
    /// The command owner beside them, when managed providers run (`session-stream/DEL-15`).
    pub(in super::super) session_commands:
        Option<super::super::session_command_composition::SessionCommandRuntime>,
}
