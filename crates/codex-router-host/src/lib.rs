//! Foreground lifecycle control for one shared Codex app-server.

mod app_server_endpoint_guard;
mod approval_notice_book;
#[cfg(any(test, feature = "test-support"))]
use switchboard_harness_controller::binding_dispatch_permit;
#[cfg(any(test, feature = "test-support"))]
use switchboard_harness_controller::binding_store_fixture;
mod built_in_provider_profile;
use switchboard_harness_controller::host_request_policy;
mod live_session_ownership_check;
pub use live_session_ownership_check::{LiveSessionOwnership, LiveSessionOwnershipCheck};
#[cfg(test)]
use switchboard_harness_controller::operation_machines;
#[cfg(any(test, feature = "test-support"))]
use switchboard_harness_controller::provider_operation_custody;
mod app_server_shutdown;
mod auth_file_reload;
mod login_reload_outcome;
pub use login_reload_outcome::LoginReloadOutcome;
mod child_diagnostics;
mod claude_code_peer_delivery_route;
mod claude_launch_log;
mod claude_peer_notice_delivery;
#[cfg(any(test, feature = "test-support"))]
pub use claude_peer_notice_delivery::{ClaudePeerMessageWriter, PeerWriteFuture};
mod claude_provider_launch_environment;
mod codex_account_doors;
mod codex_app_server_notice_delivery;
mod codex_conversation_recording_composition;
mod codex_leftover_server;
mod codex_managed_workers;
mod codex_server_process;
mod codex_server_schemas;
#[cfg(test)]
mod codex_stand_in_test_support;
mod codex_work_watch;
mod composite_approval_notice_delivery;
#[cfg(any(test, feature = "test-support"))]
pub use composite_approval_notice_delivery::{
    CompositeApprovalNoticeTestConfig, attach_single_antigravity_profile_for_test,
    composite_approval_notice_delivery_port_for_test,
};
mod composite_notice_delivery;
mod composite_wake_delivery;
#[cfg(test)]
mod host_manifest_publication_tests;
mod host_push_delivery;
#[cfg(test)]
mod managed_owner_test_support;
#[cfg(test)]
mod push_delivery_test_support;
mod rex_composition;
pub use claude_code_peer_delivery_route::ClaudeCodePeerDeliveryRoute;
mod codex_update_preparation;
mod interactive_session_bearers;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) use interactive_session_bearers::HostInteractiveSessionBearers;
#[cfg(any(test, feature = "test-support"))]
pub use interactive_session_bearers::HostInteractiveSessionBearers;
mod explicit_app_server_restart;
mod explicit_router_restart;
mod external_provider_runtime;
mod provider_acp_delivery_route;
#[cfg(test)]
#[path = "provider_acp_restore_seam_test.rs"]
mod provider_acp_restore_seam_tests;
mod provider_acp_route_claim;
use switchboard_harness_controller::provider_queue_operation_registry;
mod provider_session_command_port;
mod provider_session_scratch;
use switchboard_harness_controller::provider_session_setup;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_test_support;
#[cfg(any(test, feature = "test-support"))]
mod queued_prompt_submission;
#[cfg(any(test, feature = "test-support"))]
pub use switchboard_harness_controller::session_close_evidence;
mod session_authority_adapters;
mod session_command_adapter;
mod session_file_search;
mod session_mcp_token_adapter;
use switchboard_harness_controller::session_mcp_token_port;
pub use switchboard_harness_controller::session_owner_calls;
pub mod session_owner_door;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_execution;
use switchboard_harness_controller::session_owner_ingress;
use switchboard_harness_controller::session_owner_lifecycle_reports;
use switchboard_harness_controller::session_owner_notice;
#[cfg(any(test, feature = "test-support"))]
use switchboard_harness_controller::session_owner_preparation_fixture;
#[cfg(any(test, feature = "test-support"))]
pub use switchboard_harness_controller::session_owner_publication;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_registry;
#[cfg(test)]
mod session_owner_scripted_harness_test;
#[cfg(any(test, feature = "test-support"))]
pub use switchboard_harness_controller::session_owner_storage;
#[path = "external_provider_supervisor/wake_notice.rs"]
mod wake_notice;
#[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
mod session_owner_work_observation {
    pub(crate) use switchboard_harness_shared_mechanics::work_observation::WorkObservationSink;
}
pub use provider_queue_operation_registry::{ProviderQueueCancellationError, ProviderQueuedInput};
pub use provider_session_command_port::HostSessionCommandPort;
#[cfg(any(test, feature = "test-support"))]
pub use switchboard_harness_controller::session_store_lane;
mod provider_cache_warm;
mod provider_model_catalog_adapter;
pub use provider_acp_delivery_route::{
    ProviderAcpDeliveryRoute, ProviderCancelActiveTurnError, ProviderPromptContentsError,
    ProviderQueueAdmissionError, ProviderSteerContentsError,
};
use switchboard_harness_controller::external_provider_approval_context;
mod prompt_session_loader;
mod provider_acp_session_loading;
/// The command that carries an agent without HTTP MCP to the Router's MCP endpoints.
pub use acp_client_runtime::McpStdioBridge;
/// The Claude ACP adapter release this Router qualifies, and a read-only look at
/// the installed one, for `codex-router doctor`.
pub use acp_provider_adapters::{
    CLAUDE_ACP_PACKAGE_NAME, QUALIFIED_CLAUDE_ACP_VERSION, QUALIFIED_CLAUDE_SDK_VERSION,
    inspect_claude_acp_package_version,
};
pub use external_provider_approval_context::ExternalProviderApprovalContext;
pub use external_provider_runtime::{
    ExternalProviderAdmission, ExternalProviderLaunch, ExternalProviderPromptOutcome,
    ExternalProviderRuntime, ExternalProviderRuntimeError,
};
mod external_provider_supervisor;
#[cfg(any(test, feature = "test-support"))]
pub use external_provider_supervisor::NoticeDeliveryPauses;
pub use external_provider_supervisor::{
    ConnectionShutdown, ExternalProviderBinding, ExternalProviderSupervisor, HarnessConnection,
    ManagedAcpNoticeAdapter, PromptRefusal, PromptSelectionRefusal, ProviderPromptContentsRequest,
};
mod global_claude_executable;
mod host_configuration;
mod host_port_selection;
pub use host_port_selection::{HostPortSelection, HostPortSource, SelectedHostPort};
mod port_configuration;
pub use port_configuration::{
    HostPortOverrides, PortConfigurationError, ResolvedHostPorts, default_mcp_bind,
    parse_loopback_mcp_bind, resolve_host_ports, resolve_router_port,
};
mod host_replacement_activation;
mod host_restart_preflight;
mod host_singleton_authority;
mod lifecycle_owner;
mod lifecycle_state;
mod lifecycle_telemetry;
mod local_caller_descent;
mod managed_app_server;
mod operator_connection;
mod operator_messages;
mod owned_router;
mod owner_identity_resolution;
mod process_group_child;
mod provider_settings_section;
mod router_credential_migration;
pub use provider_settings_section::{
    CacheWarmSetting, ProviderConfigurationEntries, ProviderConfigurationEntry,
};
mod router_settings;
pub use router_settings::{
    ROUTER_SETTINGS_FILE_NAME, RouterSettingsError, RouterSettingsSection,
    load_or_create_provider_settings, read_provider_settings, read_router_settings_section_json,
    router_settings_path,
};
mod codex_thread_loading;
mod provider_endpoint_capabilities;
mod provider_mcp_servers;
pub use provider_mcp_servers::router_endpoints;
mod provider_startup_composition;
pub use provider_session_machines::ProviderSessionActivity;
pub use provider_startup_composition::ExternalProviderStartup;
use switchboard_harness_controller::provider_operation_settlement;
pub type ProviderSteeringOutcome = acp_client_runtime::ProviderSteeringOutcome<
    collaboration_protocol::OperationId,
    external_provider_approval_context::ExternalProviderApprovalContext,
>;
mod recipient_antigravity_inventory;
mod recipient_codex_inventory;
mod recipient_inventory_readability;
pub mod recipient_session_inventory;
mod recipient_terminal_inventory;
mod router_compatibility;
mod router_executable_observation;
mod saved_session_program;
mod session_message_route_composition;

pub use app_server_endpoint_guard::AppServerEndpointError;
pub use app_server_endpoint_guard::require_unowned_app_server_endpoint;
pub use app_server_shutdown::APP_SERVER_GRACE_PERIOD;
pub use app_server_shutdown::APP_SERVER_SHUTDOWN_TIMEOUT;
pub use app_server_shutdown::AppServerShutdownDeadlines;
pub use app_server_shutdown::AppServerShutdownError;
pub use app_server_shutdown::ExpectedExit;
pub use app_server_shutdown::ShutdownAction;
pub use app_server_shutdown::ShutdownOutcome;
pub use managed_app_server::AppServerChild;
pub use managed_app_server::AppServerLaunchPlan;
pub use managed_app_server::AppServerReadiness;
pub use managed_app_server::AppServerReadinessError;
pub use managed_app_server::RemoteControlServerName;

pub use codex_update_preparation::UpdateDeadlineError;
pub use codex_update_preparation::UpdateDeadlines;
pub use codex_update_preparation::UpdateResult;
pub use host_configuration::HostConfig;
pub use host_configuration::HostConfigInputs;
mod remote_access;
pub use remote_access::RemoteAccess;
mod tailscale_exposure;
mod tailscale_process;
mod tailscale_status;
pub use host_configuration::HostCoordinationPaths;
pub use host_configuration::HostDeadlineError;
pub use host_configuration::HostDeadlineInputs;
pub use host_configuration::HostDeadlines;
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
pub use host_configuration::HostSessionKeyCustodyFixture;
pub use host_configuration::router_collaboration_directory;
pub use host_singleton_authority::HostInstance;
pub use host_singleton_authority::HostInstanceLock;
pub use host_singleton_authority::InstanceAcquireError;
pub use host_singleton_authority::inherited_lock_environment;
pub use host_singleton_authority::inherited_lock_marker;
pub use lifecycle_owner::HostError;
pub use lifecycle_owner::HostExit;
pub use lifecycle_owner::HostRuntime;
pub use lifecycle_owner::ManagedChildLaunchPlans;
pub use lifecycle_owner::ManagedUpdateInputs;
pub use lifecycle_owner::PreExecTelemetry;
/// One `host.sock` exchange through the lifecycle owner's real accept and
/// dispatch path, for tests that drive the operator socket.
#[cfg(all(debug_assertions, feature = "test-support"))]
pub use lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange;
pub use lifecycle_state::AppServerCondition;
pub use lifecycle_state::ExecutableRelation;
pub use lifecycle_state::HostOperation;
pub use lifecycle_state::HostPhase;
pub use lifecycle_state::HostSnapshot;
pub use lifecycle_state::HostSnapshotDimensions;
pub use lifecycle_state::HostedReadiness;
pub use lifecycle_state::LifecycleOutcome;
pub use lifecycle_state::LifecycleOutcomeClassification;
pub use lifecycle_state::RecoveryBudget;
pub use lifecycle_state::RemoteControlCondition;
pub use lifecycle_state::RemoteControlIdentity;
pub use lifecycle_state::RouterCondition;
pub use operator_messages::FullAccessTargetRequest;
pub use operator_messages::HostProgress;
pub use operator_messages::HostTerminalResponse;
pub use operator_messages::MAX_OPERATOR_FRAME_BYTES;
pub use operator_messages::OPERATOR_PROTOCOL_VERSION;
pub use operator_messages::OperatorFrame;
pub use operator_messages::OperatorProtocolError;
pub use operator_messages::OperatorRequest;
pub use operator_messages::TerminalClassification;
pub use operator_messages::decode_operator_frame;
pub use operator_messages::decode_operator_request;
pub use operator_messages::encode_operator_frame;
pub use operator_messages::encode_operator_request;
pub use operator_messages::{HarnessAccountsStatusReport, LiveHarnessAccountStatus};
pub use operator_messages::{RexChatReport, RexPaneReport, RexPanesReport, RexTryReport};
pub use owned_router::ROUTER_SHUTDOWN_TIMEOUT;
pub use owned_router::RouterChild;
pub use owned_router::RouterOwnership;
pub use owned_router::RouterShutdownError;
pub use owned_router::RouterShutdownOutcome;
pub use process_group_child::ChildCommandSpec;
pub use process_group_child::ChildOutput;
#[cfg(feature = "test-support")]
pub use process_group_child::ChildProcessObservation;
pub use process_group_child::ProcessGroupChild;
pub use process_group_child::ProcessGroupError;
pub use router_compatibility::RouterProbeError;
pub use router_compatibility::RouterProbeResult;
pub use router_compatibility::probe_router;
pub use router_executable_observation::{
    RouterExecutableObserver, RouterExecutableRelation, SharedRouterExecutableCheck,
};
pub use switchboard_message_system::{
    MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
};
pub use switchboard_session_registration::{
    AdmissionSelection, AdmittedSessionSummary, PendingSessionAdmissionSummary, ResolvedWorkspace,
    SessionApprovalAction, SessionApprovalStanding, SessionApprovalSummary, WorkspaceAction,
    WorkspaceCursor, WorkspaceEntry, WorkspacePage, WorkspaceReply, WorkspaceSelectionError,
    WorkspaceSource,
};
mod backend_publication;
pub use backend_publication::BackendPublication;
mod collaboration_runtime;
pub(crate) use collaboration_runtime::HostCollaborationInputs;
#[cfg(any(test, feature = "test-support"))]
pub use collaboration_runtime::approval_startup::{
    ApprovalLogEffects, ComposedApprovalCore, compose_approval_core,
};
pub use collaboration_runtime::scratch_sweep::{
    LoggedScratchSweepEvents, SCRATCH_RETRY_DELAY, SCRATCH_UNUSED_RETENTION, ScratchSweepClock,
    ScratchSweepEvents, ScratchSweepFailure, ScratchSweepReport, SystemScratchSweepClock,
};
pub use collaboration_runtime::{
    BackendSchemaEvidence, CollaborationFailure, CollaborationRuntime, CollaborationRuntimeInputs,
    ExternalProviderLaunchBinding, FULL_ACCESS_LAUNCH_REFUSAL, claude_servers_of,
};
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
pub use collaboration_runtime::{
    HostConnectorServersFixture, HostMessageSystemFixture, MessageSystemTestStart,
    TEST_TAILSCALE_HTTPS_PORT, TestTailscaleExposure,
};

mod native_schema_cache;
mod native_schema_exports;

mod debug_readiness_timing;
pub use debug_readiness_timing::record as record_debug_readiness_timing;

mod provider_schedule_delivery;

mod session_account_pin_store;
pub use session_account_pin_store::ProviderSessionAccountPinStore;

mod account_exhaustion_notice_bridge;
pub use account_exhaustion_notice_bridge::{
    AccountExhaustionNoticeBridge, MessageUnitExhaustionDelivery,
};
mod antigravity_managed_workers;
mod capability_home;
mod claude_account_startup;
mod claude_managed_workers;
mod claude_workspace_plugins;
mod delegate_parent_resolution;
mod harness_accounts_antigravity;
mod harness_accounts_antigravity_compose;
mod harness_accounts_claude;
mod harness_accounts_codex;
mod harness_accounts_composition;
mod harness_accounts_cursor;
mod harness_accounts_error;
mod harness_accounts_managed;
mod harness_accounts_startup;
mod harness_default_homes;
#[cfg(feature = "runtime-test-support")]
mod managed_account_pool_test_support;
mod managed_login_change;
mod managed_worker_start;
pub use harness_accounts_error::HarnessAccountsError;
pub use harness_default_homes::HarnessDefaultHomes;
mod harness_accounts_grok;
mod harness_warm_account_pin_gate;
mod helper_turn_notifier_wiring;
mod restart_interrupted_resumer;
pub use harness_accounts_claude::apply_claude_launch_spec;
pub use harness_accounts_composition::{
    HarnessAccountsRuntime, HarnessCliPaths, HostAccountAdapterRegistry, HostAccountAdapters,
};

#[cfg(feature = "runtime-test-support")]
pub use managed_account_pool_test_support::{AccountPoolForTest, LaunchForTest, ProgramForTest};
#[cfg(feature = "runtime-test-support")]
pub use provider_cache_warm::WarmAccountPinGate;
