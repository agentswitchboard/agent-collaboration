//! What this Mac is enrolled as, for a local peer that would otherwise need it configured.
//! It names identities and a public address, and holds no credential.
use crate::broker_wire::LocalEnrollmentReply;
use uuid::Uuid;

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
