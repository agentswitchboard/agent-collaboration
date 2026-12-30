//! ACP-agent connection routing and Codex Session translation.
#[cfg(any(test, feature = "test-support"))]
extern crate self as codex_acp_adapter;
mod acp_connection_dispatch;
mod acp_connection_router;
mod acp_connection_transport;
mod acp_frame_transport;
mod assistant_text_projection;
mod codex_approvals;
#[path = "codex_approvals/guardian_escalation.rs"]
mod guardian_escalation;
pub use codex_approvals::{
    CodexAdmission, CodexApprovalAttachment, CodexApprovalHarness, CodexApprovals, CodexTurn,
    NativeReply,
};
pub use guardian_escalation::GuardianApprovalCommand;
mod connection_negotiation;
mod conversation_operation_recorder;
mod final_reply_selection;
pub use final_reply_selection::FinalReplySelection;
mod history_projection;
mod lazy_codex_session_route;
mod managed_codex_launch;
mod mcp_configuration;
mod router_thread_servers;
pub use managed_codex_launch::{ManagedCodexLaunch, PendingCodexBinding};
mod native_answer_table;
mod native_prompt_execution;
mod native_refusal_log;
mod orphan_drain;
pub use native_refusal_log::NativeRefusalLog;
mod permission_translation;
mod prompt_connection_task;
mod prompt_content_translation;
mod prompt_settlement;
mod prompt_turn_observer;
mod queued_frame_budget;
mod scratch_scope_register;
mod session_connection_registry;
mod session_creation;
mod stored_session_listing;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub use acp_connection_dispatch::{AcpConnectionInputs, AcpStoredSessions, serve_acp_connection};
pub use acp_connection_router::{
    AcpConnectionContext, AcpFirstRequestGate, AcpFrontendClose, AcpRouteFuture, AcpSessionRoute,
    serve_acp_router_connection, serve_acp_router_connection_until,
    serve_acp_router_connection_until_with_gate,
};
pub use acp_connection_transport::{
    AcpRouterChannels, AcpWireChannels, acp_connection_channels, run_acp_transport,
};
pub use acp_frame_transport::{read_acp_frame, write_acp_frame};
pub use lazy_codex_session_route::{
    CodexAdmissionSource, CodexSessionAccess, lazy_codex_session_route,
};
pub use prompt_connection_task::{
    PromptCommand, PromptTaskCompletion, PromptTaskInputs, run_prompt_task,
    run_prompt_task_with_observer,
};
pub use queued_frame_budget::{AcpOutputSender, QueuedAcpFrame, bounded_acp_output};
pub use router_thread_servers::{RouterThreadGrant, RouterThreadResumeConfig, RouterThreadServers};
pub use scratch_scope_register::{ScratchScopeLease, ScratchScopeRegister};
pub use session_connection_registry::{
    AcpSessionRegistry, HeldBindingCheckout, SessionRegistryError, UnmaterializedBindingStore,
};
pub use stored_session_listing::NativeStoredSessions;
mod tool_progress_projection;
pub use assistant_text_projection::{PromptTarget, TextProjectionError, project_assistant_text};
pub use collaboration_protocol::{
    ACP_SCHEMA_BYTES, ACP_SCHEMA_DIGEST, AcpSchemaCatalog, AcpSchemaError,
};
pub use connection_negotiation::{AcpNegotiation, AcpNegotiationError};
pub use conversation_operation_recorder::{
    ConversationOperationRecorder, ConversationRecordFuture,
};
pub use history_projection::{HistoryProjectionError, project_history};
pub use mcp_configuration::{McpConfiguration, McpConfigurationError};
pub use native_prompt_execution::{PendingAcpPrompt, PromptEvent, PromptExecutionError};
mod question_translation;
pub use prompt_content_translation::{
    PromptContentError, TranslatedPrompt, translate_prompt_content,
};
pub use prompt_settlement::{NativeInterruptionState, NativePromptTerminal, PromptSettlement};
pub use prompt_turn_observer::{CodexPromptTurnEnded, CodexPromptTurnObserver};
pub use session_creation::{
    AcpSessionBinding, CreateActorPolicy, SessionSetupError, SessionSetupInputs,
};
mod session_presence;
pub use session_presence::CodexSessionPresence;
pub use tool_progress_projection::{ToolProjectionError, project_tool_progress};

mod session_setup_task;

mod cancellation_barrier;
pub use cancellation_barrier::CancellationBarrier;
