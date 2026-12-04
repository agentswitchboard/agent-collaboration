#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Exposes the supervisor's active schedule destinations and its owning store.

use super::super::ExternalProviderSupervisor;
use collaboration_protocol::{SessionId, SessionRef};
use std::sync::Arc;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

impl ExternalProviderSupervisor {
    pub(crate) fn schedule_targets(
        &self,
        session_id: SessionId,
    ) -> impl Iterator<Item = SessionRef> + '_ {
        self.inner
            .bindings
            .iter()
            .filter(|(_, binding)| !binding.retirement.is_cancelled())
            .map(move |(endpoint, _)| SessionRef {
                endpoint: endpoint.clone(),
                session_id: session_id.clone(),
            })
    }

    pub(crate) fn schedule_store(&self) -> &Arc<Mutex<ProviderOperationStore>> {
        &self.inner.store
    }

    #[cfg(test)]
    pub(crate) fn schedule_fixture_binding() -> collaboration_protocol::ProviderBindingIdentity {
        super::super::tests::binding()
    }
}
