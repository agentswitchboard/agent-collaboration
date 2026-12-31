//! The collaboration API: three stateless MCP endpoints over the typed collaboration
//! application, served on every listener the Host holds.

mod boot_epoch_header;
mod collaboration_api_router;
mod local_collaboration;
mod loopback_bind_address;
mod mcp_server;
pub use mcp_server::endpoint_tool_names;
mod native_schema_definitions;
mod request_origin_guard;
mod router_executable_check;
mod session_read_admission;
mod tool_call_registry;
mod tool_hints;

pub use mcp_server::{
    ReadConnectionPool, ReaderPoolLimits, SavedLoad, SavedSessionLoads, SessionReadServing,
};
pub use session_read_admission::{LOCAL_OWNER_PROOF_HEADER, SessionReadAdmission};
#[cfg(test)]
#[path = "../tests/support/read_ticket_fixture.rs"]
mod read_ticket_fixture;
#[cfg(test)]
mod session_read_http_tests;

pub use collaboration_api_router::{
    CallerDescent, CollaborationApiConfig, CollaborationApiListener, CollaborationApiRouter,
    DEFAULT_CONCURRENT_REQUESTS, LocalCallers, LocalPeerObserver, LookPlace, ObservedAncestor,
    ObservedConnection, collaboration_api_router, serve_collaboration_api,
    serve_local_collaboration_api,
};
pub use loopback_bind_address::{LoopbackBindAddress, LoopbackBindAddressError};
pub use native_schema_definitions::NativeSchemaDefinitions;
pub use router_executable_check::{FixedRouterExecutableRelation, RouterExecutableCheck};
/// One request slot held until a test releases it; for admission tests here and in other crates.
#[cfg(any(test, feature = "test-support"))]
pub mod request_slot_holder;
#[cfg(feature = "test-support")]
pub mod test_support;

#[cfg(test)]
mod admitted_chat_http_tests;
#[cfg(test)]
mod api_test_harness;
#[cfg(test)]
mod approval_tools_http_tests;
#[cfg(test)]
mod carrier_response_loss_http_tests;
#[cfg(test)]
mod codex_conversation_cancel_http_tests;
#[cfg(test)]
mod collaboration_api_router_tests;
#[cfg(test)]
mod mcp_remediation_tests;
#[cfg(test)]
mod mcp_session_auth_http_tests;
#[cfg(test)]
mod observation_streaming_tests;
#[cfg(test)]
mod permission_entry_path_tests;
#[cfg(test)]
mod provider_conversation_http_tests;
#[cfg(test)]
mod provider_conversation_live_http_tests;
#[cfg(test)]
mod provider_stdio_diagnostic_http_tests;
mod proxy_authority;
#[cfg(test)]
mod proxy_authority_tests;
mod readiness_proof;
#[cfg(test)]
mod ticket_header_budget_http_tests;
#[cfg(test)]
mod unix_origin_tests;
pub use proxy_authority::ProxyAuthority;
pub use readiness_proof::{READINESS_PROOF_HEADER, ReadinessProof};
