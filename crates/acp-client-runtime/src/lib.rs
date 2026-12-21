//! ACP client transport and provider Session ownership.
//!
//! ACP SDK values are decoded inside this crate, not exposed as default client APIs.
//!
//! ```compile_fail
//! let _ = acp_client_runtime::ProviderCapabilityReport::from_initialize;
//! ```
//!
//! ```compile_fail
//! let _ = acp_client_runtime::provider_prompt_content::acp_blocks_from_prompt_content;
//! ```
//!
//! ```compile_fail
//! let _ = acp_client_runtime::acp_operation_error;
//! ```
//!
//! ```compile_fail
//! let _ = acp_client_runtime::sanitized_initialization_error;
//! ```
//!
//! ```compile_fail
//! let _ = acp_client_runtime::approval_presentation;
//! ```
//!
//! ```compile_fail
//! let _ = acp_client_runtime::map_external_permission_options;
//! ```
//!
//! ```compile_fail
//! let _ = acp_client_runtime::ExternalProviderRuntimeError::UnsupportedProtocol {
//!     actual: agent_client_protocol::schema::ProtocolVersion::V0,
//! };
//! ```

#[cfg(feature = "test-support")]
pub mod acp_owner_fixture {
    pub use crate::fixture_legacy_client::FixtureClient;
    pub use crate::policy_fixture_client::PolicyFixtureClient;
}
#[cfg(feature = "test-support")]
#[path = "test_support/acp_projection_fixture.rs"]
pub mod acp_projection_fixture;
mod acp_protocol_version;
pub mod acp_transport;
mod agent_session_client;
pub mod approval_bridge;
mod approval_cancel_drain;
mod approval_context;
mod approval_drain;
mod approval_presentation;
mod approval_response_barrier;
mod approval_turn_cancellation;
mod callback_router;
mod external_permission_options;
#[cfg(feature = "test-support")]
#[path = "test_support/fixture_legacy_client.rs"]
mod fixture_legacy_client;
#[cfg(any(test, feature = "test-support"))]
#[path = "test_support/fixture_policy.rs"]
mod fixture_policy;
#[cfg(any(test, all(debug_assertions, feature = "test-observation")))]
pub mod handover_test_control;
mod in_folder_allowance;
mod interaction_port;
mod item_size_bounds;
pub mod owner_acp_binding;
mod owner_callback_routing;
#[cfg(any(test, feature = "test-observation"))]
mod owner_opening_disposal;
mod owner_restore_updates;
pub mod owner_session_creation;
mod owner_session_replay;
pub mod owner_wire;
#[cfg(feature = "test-support")]
#[path = "test_support/acp_owner_fixture.rs"]
mod policy_fixture_client;
mod provisional_permission_routes;
mod router_mcp_tool_allowance;
#[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
pub mod work_call_observation;
pub use owner_wire::{owner_session_open, owner_session_setting, owner_session_stream};
mod permission_mode_plan;
mod provider_acp_error_mapping;
mod provider_behavior;
mod provider_callback_claims;
mod provider_capability_report;
mod provider_client_contract;
mod provider_cursor_plan_items;
mod provider_frame_observation;
mod provider_item_drafts;
mod provider_item_projection;
mod provider_model_picker;
mod provider_persistence_target;
mod provider_prompt_content;
mod provider_prompt_result_codec;
mod provider_restore_failure;
mod provider_session_settings;
mod provider_setting_application;
mod provider_settings_catalog_codec;
mod provider_transport_diagnostics;
mod provider_update_kind;
mod session_event_sink;
pub mod session_owner_task;
mod session_start_folders;
#[cfg(feature = "test-support")]
pub mod sim_points;
mod transport_run;

#[cfg(test)]
extern crate self as acp_client_runtime;
#[cfg(test)]
#[path = "lib_test.rs"]
mod public_type_exports_test;
#[cfg(test)]
#[path = "../tests/support/provider_behavior.rs"]
mod test_behavior;

pub use acp_protocol_version::AcpProtocolVersion;
mod mcp_http_server;
pub use agent_session_client::*;
pub use approval_drain::OwnerApprovalDrain;
pub(crate) use approval_presentation::reviewed_approval_fields;
pub use approval_turn_cancellation::{OwnerApprovalBindings, OwnerApprovalLease};
pub use external_permission_options::RefusedPermissionOption;
pub(crate) use external_permission_options::map_permission_options;
pub(crate) use interaction_port::AcpRequestPolicy;
pub use interaction_port::{
    AcpRequestPayloads, ApprovalPortOutcome, CanonicalRequestPayloads, InteractionFuture,
    RefusedApprovalOffer,
};
#[cfg(any(test, feature = "test-support"))]
pub use interaction_port::{FixtureCancellation, InteractionPort};
pub use mcp_http_server::{McpHttpServer, McpStdioBridge};
pub use permission_mode_plan::{
    AUTO_PERMISSION_MODE, AutoPermissionMode, AutoRealization, PermissionModePlan,
    PermissionModeReason, PermissionModeRefusal, PermissionModeReport, RequestedPermissionMode,
    RestoredModeDifference, plan_permission_mode,
};
pub use provider_behavior::*;
pub use provider_capability_report::ProviderCapabilityReport;
pub use provider_client_contract::{LaunchEnvPolicy, ProviderPromptDispatchObservation};
pub use provider_client_contract::{ProviderSessionActivity, ProviderSteeringOutcome};
pub use provider_item_drafts::DEBUG_DROP_TOOL_INPUT_ENV;
pub use provider_model_picker::ProviderModelPicker;
pub use provider_persistence_target::ProviderPersistenceTarget;
pub use provider_restore_failure::{RestoreFailure, RestorePhase};
pub use provider_session_settings::{
    AppliedProviderSetting, FailedProviderSetting, FastRequest, InvalidSettingSessionDisposition,
    NotAppliedProviderSetting, ProviderSettingApplication, ProviderSettingRequest,
    RequestedProviderSettings,
};
#[cfg(feature = "test-support")]
pub use router_mcp_tool_allowance::router_mcp_tool_allowance_for_test;
pub use session_event_sink::{
    EventSinkClosed, GenerationPublication, HarnessCallbackEventSink, HistoryReplayFuture,
    HistoryReplayUnavailable, SessionEventSink,
};
pub use switchboard_harness_contracts::McpSessionAuth;

#[cfg(feature = "test-observation")]
pub const MAX_ACP_FRAME_BYTES: usize = agent_session_client::MAX_ACP_FRAME_BYTES;

#[cfg(any(test, feature = "test-observation"))]
/// Process-wide incoming frame-limit count; compare readings around an operation.
pub fn provider_frame_limit_exceeded_count_for_test() -> u64 {
    agent_session_client::frame_limit_exceeded_count_for_test()
}

#[cfg(feature = "test-observation")]
pub fn acp_operation_error_for_test(
    error: agent_client_protocol::Error,
) -> ExternalProviderRuntimeError {
    agent_session_client::acp_operation_error(error)
}

#[cfg(feature = "test-observation")]
pub fn sanitized_initialization_error_for_test(error: &agent_client_protocol::Error) -> String {
    agent_session_client::sanitized_initialization_error(error)
}

#[cfg(feature = "test-observation")]
pub fn sanitized_acp_error_for_test(
    error: &agent_client_protocol::Error,
    method: &str,
    stage: &str,
) -> String {
    agent_session_client::sanitized_acp_error(error, method, stage)
}
