//! Reusable collaboration SDK: typed calls to the collaboration API and the carrier clients.
/// The port every Central-backed tool submits through, and the refusals and write statuses it
/// answers in.
pub use central_tool_port;
/// Shared request, result, identity and schema definitions used by the service.
pub use collaboration_protocol as protocol;
/// The message unit's port and the direct-message tools' contracts.
pub use switchboard_coordination_ports;
/// The workspace and board tool contracts and the one result every Central-backed tool returns.
pub use switchboard_workspace_ports;
/// Message-board request, result and validated domain types.
pub mod board {
    pub use message_board::*;
}
mod admission_overload;
mod server_start_wait;
pub use server_start_wait::with_server_wait_reporter;
mod api_connection;
mod collaboration_access;
mod collaboration_client;
pub mod interactive_session_token;
pub mod mcp_stdio_bridge;
mod provider_conversations;
pub mod re2_schema_patterns;
mod rex_pane_announcement;
pub use acp_conversation::{
    codex_remote_session_new_params, codex_session_new_params, prepare_codex_session_new,
};
pub use collaboration_access::{
    CollaborationAccess, LocalCodexCreateFuture, LocalCollaboration, LocalFuture,
};
pub use provider_conversations::ProviderConversations;
pub use rex_pane_announcement::RexPaneOfChat;
mod operation_error;
pub use collaboration_client::{ClientError, CollaborationClient, RouterIdentity};
pub use collaboration_protocol::EndpointInventory;
pub use collaboration_protocol::{
    AdapterOperationFailure as OperationFailure, OperationEffect, OperationFailureKind,
};
pub use operation_error::{OperationError, operation_failure_from_client_error};
static OBSERVED_SERVICE_VERSION: std::sync::OnceLock<std::sync::Mutex<String>> =
    std::sync::OnceLock::new();
pub(crate) fn record_service_version(version: &str) {
    if let Ok(mut stored) = OBSERVED_SERVICE_VERSION
        .get_or_init(|| std::sync::Mutex::new(String::new()))
        .lock()
    {
        *stored = version.to_owned();
    }
}
/// The service version this process read from the manifest, or `None` before any
/// client connected. An empty string is not a version.
#[must_use]
pub fn observed_service_version() -> Option<String> {
    OBSERVED_SERVICE_VERSION
        .get()
        .and_then(|value| value.lock().ok().map(|version| version.clone()))
        .filter(|version| !version.is_empty())
}

static ROUTER_VERSION_WARNING_PRINTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn warn_on_router_version_mismatch(
    client_name: &str,
    client_version: &str,
    service_version: &str,
) {
    let executable_name = std::env::current_exe().ok().and_then(|path| {
        path.file_name()
            .and_then(std::ffi::OsStr::to_str)
            .map(str::to_owned)
    });
    if let Some(warning) = router_version_warning(
        client_name,
        client_version,
        service_version,
        executable_name.as_deref(),
    ) && !ROUTER_VERSION_WARNING_PRINTED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        eprintln!("{warning}");
    }
}

fn router_version_warning(
    client_name: &str,
    client_version: &str,
    service_version: &str,
    executable_name: Option<&str>,
) -> Option<String> {
    ((client_name == "agent-collaboration"
        || executable_name == Some("agent-collaboration"))
        && !service_version.is_empty()
        && client_version != service_version)
        .then(|| {
            format!(
                "⚠ Router Host is stale (running {service_version}, CLI {client_version}); run `codex-router host restart`"
            )
        })
}

#[expect(
    dead_code,
    reason = "shared fixture module serves separate integration targets with different helper subsets"
)]
/// The scripted API the integration tests also use, for this crate's unit tests.
#[cfg(test)]
#[path = "../tests/support/scripted_api.rs"]
mod scripted_api;

#[cfg(test)]
mod router_version_warning_tests {
    use super::router_version_warning;

    #[test]
    fn only_agent_collaboration_version_mismatch_warns() {
        assert_eq!(
            router_version_warning("agent-collaboration", "0.1.37", "0.1.36", None).as_deref(),
            Some(
                "⚠ Router Host is stale (running 0.1.36, CLI 0.1.37); run `codex-router host restart`"
            )
        );
        assert_eq!(
            router_version_warning("other-client", "0.1.37", "0.1.36", None),
            None
        );
        assert!(
            router_version_warning(
                "conversation-client",
                "0.1.37",
                "0.1.36",
                Some("agent-collaboration")
            )
            .is_some()
        );
        assert_eq!(
            router_version_warning("agent-collaboration", "0.1.37", "0.1.37", None),
            None
        );
    }
}

mod native_endpoint_selector;
pub use native_endpoint_selector::{resolve_public_native, resolve_public_native_for_endpoint};

mod observation_session;
mod provider_session_observation;
pub use collaboration_protocol::{
    BoundedObservationRequest, BoundedObservationResult, ObservationEndReason,
    ObservationEventNotification,
};
pub use observation_session::{NativeObservation, ObservationEventSink};
pub use provider_session_observation::SessionObservation;

mod acp_conversation;
pub use acp_conversation::AcpConversation;
mod conversation_actor;
mod conversation_client;
mod conversation_contract;
mod conversation_operation_result;
mod conversation_session_operations;
mod owner_identity_resolution;
pub use conversation_actor::ConversationActor;
pub use conversation_client::{
    ConversationCancelInput, ConversationClient, ConversationClientError, ConversationCreateInput,
    ConversationCreatePromptInput, ConversationLoadInput, ConversationPromptInput,
};
pub use conversation_operation_result::{
    ConversationCreatePromptOutcome, ConversationOperationResult, ConversationSettlement,
    ConversationSettlementDetail, ConversationStopReason, ProviderLoadOutput, ProviderPromptOutput,
    RemoteCreatePromptResult,
};
pub use owner_identity_resolution::{OwnerIdentityError, resolve_owner_human_id};
mod provider_conversation_operations;
#[cfg(test)]
mod provider_conversation_operations_test;
pub use conversation_contract::{
    ConversationCreatePromptError, ConversationCreatePromptRequest, ConversationCreatePromptResult,
    ConversationCreateRequest, ConversationCreateResult, ConversationEnd, ConversationEvent,
    ConversationPromptRequest, ExistingConversationPromptError, ExistingConversationPromptRequest,
    ExistingConversationPromptResult, PublicPromptContent,
};
mod acp_transport_connection;
pub use acp_transport_connection::AcpTransportConnection;

mod service_directory;
pub use service_directory::{
    COLLABORATION_SERVICE_DIRECTORY_NAME, ServiceDirectoryError, ServiceDirectoryOptions,
    resolve_service_directory,
};
mod native_transport_connection;
pub use native_transport_connection::{
    NATIVE_WEBSOCKET_FRAME_LIMIT, NativeTransportConnection, NativeTransportError,
};

pub mod session_catalog;
