#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Exposes the supervisor's active schedule destinations and its owning store.

use super::super::ExternalProviderSupervisor;
#[cfg(any(test, feature = "test-support"))]
use collaboration_protocol::{SessionId, SessionRef};

impl ExternalProviderSupervisor {
    #[cfg(any(test, feature = "test-support"))]
    pub fn schedule_targets_for_test(&self, session_id: SessionId) -> Vec<SessionRef> {
        self.schedule_targets(session_id).collect()
    }

    #[cfg(test)]
    pub(crate) fn schedule_fixture_binding() -> collaboration_protocol::ProviderBindingIdentity {
        super::super::tests::binding()
    }
}
