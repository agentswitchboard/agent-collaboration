//! Resource-backed collaboration execution, provider adapters, durable owners and workers.
mod endpoint_directory;
pub use endpoint_directory::{EndpointDirectory, EndpointInventoryReader, EndpointSnapshot};
mod native_channel_relay;
pub use native_channel_relay::{
    MAX_NATIVE_MESSAGE_BYTES, connect_native_relay, relay_native_channels,
};
mod native_generation_gate;
pub use native_generation_gate::{NativeAdmission, NativeGenerationGate};
mod local_peer_gate;
mod native_relay_listener;
mod private_socket_listener;
pub use local_peer_gate::verify_unix_socket_peer;
pub use native_relay_listener::NativeRelayListener;
pub use private_socket_listener::{OwnerOnlySocket, SocketCleanup};
mod codex_conversation_operation_recorder;
pub use codex_conversation_operation_recorder::{
    CodexConversationOperationRecorder, CodexPermissionModes,
    UnavailableConversationOperationRecorder,
};
mod app_server_event_forwarding;
mod app_server_item_metadata;
mod app_server_item_translation;
mod app_server_model_catalog;
mod app_server_token_usage;
mod native_session_notifications;
mod native_user_receipts;
pub use app_server_item_translation::{
    HistoricalTurn, TranslatedSessionItem, group_historical_turns, render_historical_turn,
    translate_session_item,
};
#[cfg(test)]
#[path = "app_server_item_translation_test.rs"]
mod app_server_item_translation_tests;
mod native_skill_reference;
mod provider_acp_content_translation;
mod provider_acp_event_projection;
/// The Router-level mode every agent accepts for "work on your own"; doors
/// whose protocol carries no mode ask for it by name (D1 spec R1).
pub(crate) const AUTO_SESSION_MODE: &str = "auto";
mod provider_acp_busy_prompt;
mod provider_acp_session_route;
mod router_session_app_server;
#[cfg(test)]
use collaboration_contracts::{InvalidProviderModelEntry, ProviderReasoningChoice};
use collaboration_contracts::{
    ProviderModelReasoning, SessionModelCatalog, SessionModelCatalogError,
};
pub use router_session_app_server::{
    AppServerConnectionError, RouterSessionAppServerContext, RouterSessionAppServerListener,
    serve_router_session_app_server_connection,
    serve_router_session_app_server_connection_with_policy,
};
mod session_delivery_router;
pub use provider_acp_session_route::ProviderAcpSessionRoute;
pub use session_delivery_router::SessionDeliveryRouter;
mod service_identity_storage;
pub use service_identity_storage::{
    load_installation_peer, load_service_identity, new_service_uuid, read_installation_peer,
    read_service_identity,
};
mod manifest_publication;
pub use manifest_publication::ManifestPublication;
mod codex_account_backends;
mod codex_backend_directory;
mod codex_generation_sequence;
mod native_control_backend;
pub use codex_account_backends::{CodexAccountBackends, CodexAccountServers};
pub use codex_backend_directory::{
    AccountFolders, CodexBackendDirectory, CodexBackendRefusal, CodexBackendUse, CodexCatalogue,
    SharedCodexBackend,
};
pub use codex_generation_sequence::CodexGenerationSequence;
pub use native_control_backend::{BackendPublicity, NativeControlBackend};
mod codex_app_server_delivery_route;
mod codex_queue_reconciliation;
mod message_effect_state;
pub use message_effect_state::classify_native_rejection;
mod native_message_dispatch;
pub use codex_app_server_delivery_route::CodexAppServerDeliveryRoute;
mod acp_channel_listener;
pub use acp_channel_listener::AcpChannelListener;
mod open_scratch_scopes;
pub use open_scratch_scopes::OpenScratchScopes;
mod unmaterialized_thread_holder;
pub use unmaterialized_thread_holder::UnmaterializedThreadHolder;
#[cfg(test)]
mod captured_warnings_test_support;
/// The failed-pass retry lives with SQLite store maintenance; the layers above this crate
/// reach it here.
pub use sqlite_storage_maintenance::{FAILED_PASS_BACKOFF, FailedPassBackoff, FailureRetry};
mod wake_driven_worker_loop;
mod wake_driven_worker_observation;
pub use wake_driven_worker_loop::{BatchOutcome, WakeDrivenWorkerLoop, WakeSource, WorkerPass};
pub use wake_driven_worker_observation::WorkerObservation;
#[cfg(any(test, feature = "test-support"))]
pub use wake_driven_worker_observation::{LoopSnapshot, SleepGate, SourceWaitProbe};

/// Test-only hooks for causal runtime steps observed through the application.
#[cfg(feature = "test-support")]
pub mod test_support;

pub mod turn_observation;

pub mod helper_turn_notifier;
mod native_scheduled_prompt_runner;
mod native_thread_status;
pub mod provider_cache_warm;
pub mod restart_interrupted_resumer;
mod scheduled_prompt_outcomes;
pub mod scheduled_prompt_runner;
pub use native_scheduled_prompt_runner::{ManagedPromptOutcome, NativeScheduledPromptRunner};
pub use scheduled_prompt_outcomes::{
    CompositeScheduledPromptRunner, ScheduledPromptOutcomes, ScheduledPromptTier,
    ScheduledPromptTierOutcome,
};
