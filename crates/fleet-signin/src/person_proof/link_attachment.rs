//! Admitted facts carried by the host across a person socket’s lifetime.

use super::{
    CheckedPersonLink, OrganizationFloor, OrganizationFloorState, PersonClientType, PersonFloor,
    PersonFloorState, PersonLinkFacts, PersonLinkSecondFactor,
};
use crate::{FenceRevision, FleetPermission};
use fleet_identity_protocol::{OrganizationId, UnixMillis};
use uuid::Uuid;
use workspace_ids::{MachineId, PersonId};

/// The private connection state accepted only from signed admission or the owning socket.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonSocketAttachment {
    /// Minted by Central for this one socket, a UUIDv7.
    connection_id: Uuid,
    /// The route the socket was admitted on; it bounds which calls it may make.
    client_type: PersonClientType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_machine_id: Option<MachineId>,
    person_id: PersonId,
    /// The person's Sign-in session the bearer was minted for, a UUIDv7.
    session_id: Uuid,
    organization_id: OrganizationId,
    permissions: Box<[FleetPermission]>,
    authorization_snapshot_at_ms: UnixMillis,
    authorization_snapshot_valid_until_ms: UnixMillis,
    person_revision: FenceRevision,
    organization_revision: FenceRevision,
    session_expires_at_ms: UnixMillis,
    #[serde(deserialize_with = "Option::deserialize")]
    second_factor: Option<PersonLinkSecondFactor>,
}

impl PersonSocketAttachment {
    pub fn admit(
        checked: &CheckedPersonLink,
        organization: &OrganizationId,
        now_ms: i64,
        organization_floor: &OrganizationFloor,
        person_floor: &PersonFloor,
        connection_id: Uuid,
    ) -> Option<Self> {
        let facts = checked.facts();
        (now_ms < checked.upgrade_expires_at_ms()
            && &facts.organization_id == organization
            && accepts_floors(facts, organization_floor, person_floor))
        .then(|| Self {
            connection_id,
            client_type: facts.client_type,
            target_machine_id: facts.target_machine_id.clone(),
            person_id: facts.person_id.clone(),
            session_id: facts.session_id,
            organization_id: facts.organization_id.clone(),
            permissions: facts.permissions.as_slice().into(),
            authorization_snapshot_at_ms: facts.authorization_snapshot_at_ms,
            authorization_snapshot_valid_until_ms: facts.authorization_snapshot_valid_until_ms,
            person_revision: facts.person_revision,
            organization_revision: facts.organization_revision,
            session_expires_at_ms: facts.session_expires_at_ms,
            second_factor: facts.second_factor.clone(),
        })
    }

    pub fn connection_id(&self) -> Uuid {
        self.connection_id
    }

    pub fn client_type(&self) -> PersonClientType {
        self.client_type
    }

    pub fn target_machine_id(&self) -> Option<&MachineId> {
        self.target_machine_id.as_ref()
    }

    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    pub fn permissions(&self) -> &[FleetPermission] {
        &self.permissions
    }

    pub fn session_expires_at_ms(&self) -> i64 {
        self.session_expires_at_ms.0
    }

    pub fn organization(&self) -> &OrganizationId {
        &self.organization_id
    }

    pub fn person(&self) -> &PersonId {
        &self.person_id
    }

    pub fn organization_revision(&self) -> i64 {
        self.organization_revision.get()
    }

    pub fn person_revision(&self) -> i64 {
        self.person_revision.get()
    }

    pub fn permits(&self, permission: FleetPermission) -> bool {
        self.permissions.contains(&permission)
    }

    pub fn second_factor(&self) -> Option<&PersonLinkSecondFactor> {
        self.second_factor.as_ref()
    }
    pub fn has_fresh_passkey_step_up(&self, now_ms: i64, within_seconds: u32) -> bool {
        self.second_factor()
            .filter(|factor| factor.method.is_passkey())
            .and_then(|factor| factor.at.0.checked_mul(1000))
            .and_then(|at| now_ms.checked_sub(at))
            .is_some_and(|age| (0..=i64::from(within_seconds) * 1000).contains(&age))
    }
    pub fn has_fresh_second_factor(&self, now_ms: i64) -> bool {
        super::admission::fresh_admin_second_factor(
            self.second_factor.as_ref().map(|factor| factor.at.0),
            now_ms,
        )
        .is_some()
    }

    pub fn effective_valid_until_ms(&self) -> i64 {
        self.authorization_snapshot_valid_until_ms
            .0
            .min(self.session_expires_at_ms.0)
    }

    pub fn is_current(&self, now_ms: i64) -> bool {
        now_ms < self.effective_valid_until_ms()
    }

    pub fn still_matches(&self, organization: &OrganizationFloor, person: &PersonFloor) -> bool {
        organization.state == OrganizationFloorState::Active
            && organization.revision.get() == self.organization_revision.get()
            && person.state == PersonFloorState::Active
            && person.revision.get() == self.person_revision.get()
    }

    pub fn is_well_formed(&self) -> bool {
        let snapshot = self.authorization_snapshot_at_ms.0;
        let snapshot_expiry = self.authorization_snapshot_valid_until_ms.0;
        ((self.client_type == PersonClientType::TuiGateway) == self.target_machine_id.is_some())
            && fleet_runtime_ports::uuid_v7(self.connection_id)
            && fleet_runtime_ports::uuid_v7(self.session_id)
            && snapshot >= 0
            && self.session_expires_at_ms.0 <= 9_007_199_254_740_991
            && snapshot_expiry <= 9_007_199_254_740_991
            && snapshot_expiry.checked_sub(snapshot).is_some_and(|life| {
                (1..=self.client_type.max_snapshot_lifetime_ms()).contains(&life)
            })
            && self.session_expires_at_ms.0 > snapshot
            && self.second_factor.as_ref().is_none_or(|factor| {
                !factor.method.is_empty() && (0..=9_007_199_254_740).contains(&factor.at.0)
            })
    }
}

fn accepts_floors(
    facts: &PersonLinkFacts,
    organization_floor: &OrganizationFloor,
    person_floor: &PersonFloor,
) -> bool {
    organization_floor.state == OrganizationFloorState::Active
        && organization_floor.revision.get() == facts.organization_revision.get()
        && organization_floor.policy_digest == facts.permission_policy_digest
        && person_floor.state == PersonFloorState::Active
        && person_floor.revision.get() == facts.person_revision.get()
        && person_floor.subject_id == facts.authorization_subject_id
}

#[cfg(test)]
#[path = "link_attachment_test.rs"]
mod tests;
