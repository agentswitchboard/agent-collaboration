//! What this Mac is enrolled as, for a local peer that would otherwise need it configured.
//! It names identities and a public address, and holds no credential.
use crate::broker_wire::LocalEnrollmentReply;
use switchboard_session_registration::InteractiveHarness;
use uuid::Uuid;

/// The harnesses a Router publishes sessions for, in the order a local peer is told them.
const PUBLISHED_HARNESSES: [InteractiveHarness; 4] = [
    InteractiveHarness::Claude,
    InteractiveHarness::Codex,
    InteractiveHarness::Antigravity,
    InteractiveHarness::Cursor,
];

/// [`LocalEnrollmentInfo::endpoint_ids`] for a Router, in the order a local peer is told them.
#[must_use]
pub fn canonical_endpoint_ids(custom: impl IntoIterator<Item = String>) -> Vec<String> {
    let custom: std::collections::BTreeSet<_> = custom.into_iter().collect();
    PUBLISHED_HARNESSES
        .into_iter()
        .map(|harness| harness.endpoint_id().to_owned())
        .chain(custom)
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalEnrollmentInfo {
    pub machine_id: Uuid,
    pub organization_id: Uuid,
    /// The enrolled Mac's owner.
    pub person_id: Uuid,
    /// The service this Router's endpoints are published under.
    pub service_id: Uuid,
    pub endpoint_ids: Vec<String>,
    /// Where the owner's Person link opens at Central; `None` without a Central target for
    /// this enrollment.
    pub person_link_url: Option<String>,
}

impl LocalEnrollmentInfo {
    pub(crate) fn described(&self) -> LocalEnrollmentReply {
        LocalEnrollmentReply::Described {
            machine_id: self.machine_id,
            organization_id: self.organization_id,
            person_id: self.person_id,
            service_id: self.service_id,
            endpoint_ids: self.endpoint_ids.clone(),
            person_link_url: self.person_link_url.clone(),
        }
    }
}

#[cfg(test)]
#[path = "local_enrollment_test.rs"]
mod tests;
