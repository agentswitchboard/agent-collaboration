//! Bind controller lease lifetimes to the Host's session MCP registry.
use crate::session_mcp_token_port::{
    GenerationTokenLeaseGuard, PendingCreateTokenGuard, RevokeRestore, SessionMcpTokenCustodyPort,
};
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use collaboration_service::{
    GenerationTokenCustody, PendingCreateTokenCustody, PreparedMcpCredential,
    SessionMcpTokenRegistry,
};
use provider_session_machines::harness_lifecycle::McpSessionAuth;
use std::sync::Arc;

pub(crate) struct HostTokenCustody(pub(crate) Arc<SessionMcpTokenRegistry>);
struct SessionLeases(GenerationTokenCustody);

fn session_auth(credential: PreparedMcpCredential) -> McpSessionAuth {
    McpSessionAuth::new(
        credential.bearer_token.as_str(),
        credential.stdio_token_file,
    )
}

impl SessionMcpTokenCustodyPort for HostTokenCustody {
    fn mint_for_create(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> Result<(McpSessionAuth, PendingCreateTokenGuard), String> {
        let (credential, pending) =
            PendingCreateTokenCustody::mint_for_create(Some(&self.0), endpoint, operation)
                .map_err(|error| error.to_string())?;
        let auth = session_auth(credential.ok_or("configured registry returned no credential")?);
        let registry = self.0.clone();
        let bind: PendingCreateTokenGuard = Box::new(move |target, generation| {
            let lease = pending.settle(Some(target.clone()))?;
            let mut leases = GenerationTokenCustody::new(Some(registry), target);
            leases.adopt_active_lease(generation, lease);
            Some(Box::new(SessionLeases(leases)))
        });
        Ok((auth, bind))
    }

    fn for_session(&self, target: SessionRef) -> Box<dyn GenerationTokenLeaseGuard> {
        Box::new(SessionLeases(GenerationTokenCustody::new(
            Some(self.0.clone()),
            target,
        )))
    }

    fn revoke_session(&self, target: &SessionRef) -> bool {
        self.0.revoke_session(target)
    }

    fn revoke_all(&self) {
        self.0.revoke_all();
    }
}

impl GenerationTokenLeaseGuard for SessionLeases {
    fn restore(
        &mut self,
        generation: u64,
    ) -> Result<Option<(McpSessionAuth, RevokeRestore)>, String> {
        let Some((credential, revoker)) = self
            .0
            .mint_for_restore(generation)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        Ok(Some((
            session_auth(credential),
            Box::new(move || revoker.revoke()),
        )))
    }

    fn revoke_generation(&mut self, generation: u64) -> bool {
        self.0.revoke_generation(generation)
    }

    fn revoke_remaining(&mut self) -> bool {
        self.0.revoke_remaining()
    }
}
