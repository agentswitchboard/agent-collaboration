//! Codex keeps its first headers while a thread remains loaded, even across close/reopen.
use crate::{PendingMcpTokenGuard, SessionMcpTokenRegistry};
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use zeroize::Zeroizing;

pub struct PendingCodexBearer {
    guard: PendingMcpTokenGuard,
    token: Zeroizing<String>,
}
pub struct CodexSessionBearerCustody {
    registry: Arc<SessionMcpTokenRegistry>,
    live_bearers: Mutex<HashMap<SessionRef, Zeroizing<String>>>,
}
impl CodexSessionBearerCustody {
    #[must_use]
    pub fn new(registry: Arc<SessionMcpTokenRegistry>) -> Self {
        Self {
            registry,
            live_bearers: Mutex::default(),
        }
    }
    fn live(&self) -> MutexGuard<'_, HashMap<SessionRef, Zeroizing<String>>> {
        self.live_bearers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    pub fn mint_pending(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> io::Result<(PendingCodexBearer, Zeroizing<String>)> {
        let (handle, token, _) = self
            .registry
            .mint_pending(endpoint, operation, None)?
            .into_parts();
        let guard = PendingMcpTokenGuard::new(self.registry.clone(), handle);
        Ok((
            PendingCodexBearer {
                guard,
                token: token.clone(),
            },
            token,
        ))
    }
    pub fn settle_for_activation(&self, pending: PendingCodexBearer, target: &SessionRef) -> bool {
        let mut live = self.live();
        if !pending.guard.bind(target.clone()) {
            return false;
        }
        live.insert(target.clone(), pending.token);
        true
    }
    pub fn ensure_bound_if_missing(
        &self,
        target: &SessionRef,
    ) -> io::Result<Option<Zeroizing<String>>> {
        let mut live = self.live();
        if let Some(token) = live.get(target)
            && self.registry.has_bound_token(target)
        {
            return Ok(Some(token.clone()));
        }
        let (_, token, _) = self.registry.mint_bound(target.clone(), None)?.into_parts();
        live.insert(target.clone(), token.clone());
        Ok(Some(token))
    }
    pub fn revoke_session(&self, target: &SessionRef) {
        let mut live = self.live();
        live.remove(target);
        self.registry.revoke_session(target);
    }
    pub fn revoke_all(&self) {
        let mut live = self.live();
        live.clear();
        self.registry.revoke_all();
    }
}
