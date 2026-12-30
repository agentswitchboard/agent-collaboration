//! Collaboration application operations and publication policy, independent of the Host executable.
pub mod collaboration_application;
pub mod collaboration_rejection;
pub use collaboration_application::{CollaborationApplication, ResultByteBudget};
#[cfg(any(test, feature = "test-support"))]
mod application_fixture;
#[cfg(any(test, feature = "test-support"))]
pub use application_fixture::ApplicationFixture;
#[cfg(any(test, feature = "test-support"))]
mod central_tool_fake;
#[cfg(any(test, feature = "test-support"))]
pub use central_tool_fake::{
    FakeCentralToolPort, RecordedPendingRead, RecordedStatusRead, ScriptedCentralOutcome,
    ScriptedPendingOutcome, ScriptedStatusOutcome,
};
pub use codex_acp_adapter::ConversationOperationRecorder;
pub use codex_acp_adapter::{ACP_SCHEMA_DIGEST, NativeStoredSessions};
pub use collaboration_protocol::{DeliveryClientReceipt, DeliveryReceipt};
mod codex_session_inventory;
mod inventory_failures;
mod response_budget;
pub use codex_session_inventory::CodexSessionInventory;
mod joined_session_event_hub;
mod native_claude_catalogue;
pub use joined_session_event_hub::{JoinedSessionEventHub, StoreRegistrationScopeLookup};
mod provider_session_inventory;
pub use provider_session_inventory::ProviderSessionInventory;
mod codex_session_bearer_custody;
mod session_mcp_token_custody;
pub use codex_session_bearer_custody::{CodexSessionBearerCustody, PendingCodexBearer};
mod session_mcp_tokens;
pub use session_mcp_token_custody::{
    GenerationLeaseRevoker, GenerationTokenCustody, PendingCreateTokenCustody,
    PreparedMcpCredential,
};
pub use session_mcp_tokens::{
    BoundSessionMcpToken, PendingMcpTokenGuard, PendingMcpTokenHandle, PendingSessionMcpToken,
    PersistentTokenError, PersistentTokenIssue, SessionMcpTokenLease, SessionMcpTokenRegistry,
};
#[cfg(test)]
mod native_control_failure_tests;

#[cfg(test)]
mod native_recorded_permission_tests;
#[cfg(test)]
mod native_result_tests;

#[cfg(any(test, feature = "test-support"))]
pub use joined_session_event_hub::provider_hub_fixture;
