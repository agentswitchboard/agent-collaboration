//! Who a provider prompt acts for and who approves what it asks: the context
//! each prompt carries into the agent's permission requests, and that a steer
//! returns for the turn it joined (design note §12.4). A leaf: it depends on
//! nothing else in the Host.

use collaboration_protocol::{OperationId, ProviderIdentity, SessionRef};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
pub struct ExternalProviderApprovalContext {
    pub(crate) approver: ProviderIdentity,
    pub(crate) target: SessionRef,
    pub(crate) operation_id: OperationId,
    pub(crate) binding_retirement: CancellationToken,
    pub(crate) owner_scope: Option<OwnerApprovalScope>,
}
#[derive(Clone, Copy, Debug)]
pub struct OwnerApprovalScope {
    pub(crate) run: provider_session_machines::SessionGeneration,
    pub(crate) turn: provider_session_machines::session_turn_machine::TurnId,
}

#[cfg(any(test, feature = "test-support"))]
impl ExternalProviderApprovalContext {
    pub fn for_test(
        approver: ProviderIdentity,
        target: SessionRef,
        operation_id: OperationId,
        binding_retirement: CancellationToken,
    ) -> Self {
        Self {
            approver,
            target,
            operation_id,
            binding_retirement,
            owner_scope: None,
        }
    }
    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }
    pub fn binding_retirement(&self) -> &CancellationToken {
        &self.binding_retirement
    }
    pub fn bind_owner_scope(
        &mut self,
        run: provider_session_machines::SessionGeneration,
        turn: provider_session_machines::session_turn_machine::TurnId,
    ) {
        self.owner_scope = Some(OwnerApprovalScope { run, turn });
    }
}
