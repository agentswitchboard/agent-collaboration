//! The controller holds leases. The Host owns credentials and revocation.
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use provider_session_machines::harness_lifecycle::McpSessionAuth;
use std::sync::Arc;

pub type RevokeRestore = Box<dyn FnOnce() -> bool + Send + Sync>;
pub type PendingCreateTokenGuard =
    Box<dyn FnOnce(SessionRef, u64) -> Option<Box<dyn GenerationTokenLeaseGuard>> + Send + Sync>;

pub trait GenerationTokenLeaseGuard: Send + Sync {
    fn restore(
        &mut self,
        generation: u64,
    ) -> Result<Option<(McpSessionAuth, RevokeRestore)>, String>;
    fn revoke_generation(&mut self, generation: u64) -> bool;
    fn revoke_remaining(&mut self) -> bool;
}

pub trait SessionMcpTokenCustodyPort: Send + Sync {
    fn mint_for_create(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> Result<(McpSessionAuth, PendingCreateTokenGuard), String>;
    fn for_session(&self, target: SessionRef) -> Box<dyn GenerationTokenLeaseGuard>;
    fn revoke_session(&self, target: &SessionRef) -> bool;
    fn revoke_all(&self);
}

pub type TokenCustody = Arc<dyn SessionMcpTokenCustodyPort>;
