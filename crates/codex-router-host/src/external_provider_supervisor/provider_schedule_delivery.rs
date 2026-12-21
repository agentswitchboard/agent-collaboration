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
            .endpoints
            .iter()
            .filter(|(_, binding)| binding.is_active())
            .map(move |(endpoint, _)| SessionRef {
                endpoint: endpoint.clone(),
                session_id: session_id.clone(),
            })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn schedule_targets_for_test(&self, session_id: SessionId) -> Vec<SessionRef> {
        self.schedule_targets(session_id).collect()
    }

    pub(crate) fn schedule_store(&self) -> &Arc<Mutex<ProviderOperationStore>> {
        &self.inner.store
    }

    #[cfg(test)]
    pub(crate) fn schedule_fixture_binding() -> collaboration_protocol::ProviderBindingIdentity {
        super::super::tests::binding()
    }
}
