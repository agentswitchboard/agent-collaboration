//! Who a provider prompt acts for and who approves what it asks: the context
//! each prompt carries into the agent's permission requests, and that a steer
//! returns for the turn it joined (design note §12.4). A leaf: it depends on
//! nothing else in the Host.

use collaboration_protocol::{CodexGeneration, OperationId, ProviderIdentity, SessionRef};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
pub struct ExternalProviderApprovalContext {
    #[cfg(any(test, feature = "test-support"))]
    pub requester: ProviderIdentity,
    #[cfg(not(any(test, feature = "test-support")))]
    #[expect(
        dead_code,
        reason = "Keep the original approval identity attached for the entire run"
    )]
    pub(crate) requester: ProviderIdentity,
    #[cfg(any(test, feature = "test-support"))]
    pub approver: ProviderIdentity,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) approver: ProviderIdentity,
    #[cfg(any(test, feature = "test-support"))]
    pub target: SessionRef,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) target: SessionRef,
    #[cfg(any(test, feature = "test-support"))]
    pub operation_id: OperationId,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) operation_id: OperationId,
    #[cfg(any(test, feature = "test-support"))]
    pub binding_generation: CodexGeneration,
    #[cfg(not(any(test, feature = "test-support")))]
    #[expect(
        dead_code,
        reason = "Keep the original approval identity attached for the entire run"
    )]
    pub(crate) binding_generation: CodexGeneration,
    #[cfg(any(test, feature = "test-support"))]
    pub binding_retirement: CancellationToken,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) binding_retirement: CancellationToken,
    #[cfg(any(test, feature = "test-support"))]
    pub owner_scope: Option<OwnerApprovalScope>,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) owner_scope: Option<OwnerApprovalScope>,
}

#[derive(Clone, Copy, Debug)]
pub struct OwnerApprovalScope {
    #[cfg(any(test, feature = "test-support"))]
    pub run: provider_session_machines::SessionGeneration,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) run: provider_session_machines::SessionGeneration,
    #[cfg(any(test, feature = "test-support"))]
    pub turn: provider_session_machines::session_turn_machine::TurnId,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) turn: provider_session_machines::session_turn_machine::TurnId,
}

impl ExternalProviderApprovalContext {
    /// Look up the exact provider session's endpoint-local custody binding.
    pub fn provider_session_id(&self) -> String {
        String::from(self.target.session_id.clone())
    }
}
