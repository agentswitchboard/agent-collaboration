//! The authority one person call brings to workspace governance: the person,
//! the organization permissions and second factor their link carries, and the
//! live floors central admitted them against.
use central_person_link::PersonSocketAttachment;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};
use std::num::NonZeroU32;
use workspace_ids::PersonId;

/// One admitted person, as workspace governance checks them.
#[derive(Clone, Debug)]
pub struct GovernanceCaller {
    organization: OrganizationId,
    person: PersonId,
    permissions: Vec<FleetPermission>,
    second_factor_fresh: bool,
    passkey_step_up_fresh: bool,
    organization_floor: OrganizationFloor,
    person_floor: PersonFloor,
}

impl GovernanceCaller {
    /// The authority of an admitted person link at `now_ms`, against the
    /// floors central just read under the organization turn.
    pub(crate) fn from_person_link(
        connection: &PersonSocketAttachment,
        now_ms: i64,
        organization_floor: OrganizationFloor,
        person_floor: PersonFloor,
    ) -> Self {
        Self {
            organization: connection.organization().clone(),
            person: connection.person().clone(),
            permissions: connection.permissions().to_vec(),
            second_factor_fresh: connection.has_fresh_second_factor(now_ms),
            passkey_step_up_fresh: second_factor_window()
                .is_ok_and(|window| connection.has_fresh_passkey_step_up(now_ms, window.get())),
            organization_floor,
            person_floor,
        }
    }

    /// A caller assembled by a test from floors read under the same turn.
    #[cfg(feature = "test-support")]
    pub(crate) fn for_test(
        organization: OrganizationId,
        person: PersonId,
        permissions: Vec<FleetPermission>,
        second_factor_fresh: bool,
        organization_floor: OrganizationFloor,
        person_floor: PersonFloor,
    ) -> Self {
        Self {
            organization,
            person,
            permissions,
            second_factor_fresh,
            passkey_step_up_fresh: false,
            organization_floor,
            person_floor,
        }
    }

    pub(crate) fn person(&self) -> &PersonId {
        &self.person
    }

    pub(crate) fn organization(&self) -> &OrganizationId {
        &self.organization
    }

    pub(crate) fn permits(&self, permission: FleetPermission) -> bool {
        self.permissions.contains(&permission)
    }

    pub(crate) fn has_fresh_second_factor(&self) -> bool {
        self.second_factor_fresh
    }

    pub(crate) fn has_fresh_passkey(&self) -> bool {
        self.passkey_step_up_fresh
    }

    /// The live organization revision, pinned on an Ask-to-Join request.
    pub(crate) fn organization_revision(&self) -> i64 {
        self.organization_floor.revision.get()
    }

    /// The live person revision, pinned on an Ask-to-Join request.
    pub(crate) fn person_revision(&self) -> i64 {
        self.person_floor.revision.get()
    }

    /// Guards that refuse the commit if either floor moved since admission.
    pub(crate) fn floor_guards(&self) -> Result<Vec<GuardedStatement>, StoreFailure> {
        let organization = self.organization.as_str();
        Ok(vec![
            organization_guard(organization, &self.organization_floor)?,
            person_guard(organization, self.person.as_str(), &self.person_floor)?,
        ])
    }
}

/// The second-factor window every refusal reports.
pub(crate) fn second_factor_window() -> Result<NonZeroU32, StoreFailure> {
    u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or(StoreFailure::Unavailable)
}
