use fleet_identity_protocol::OrganizationId;
use fleet_signin::person_proof::PersonSocketAttachment;
use workspace_ids::PersonId;

/// The only transition is Admitted to Ended. The transport drops Ended sockets.
#[derive(Clone)]
pub enum PersonConnectionState {
    Admitted(PersonSocketAttachment),
    Ended,
}

impl PersonConnectionState {
    pub fn check_time(&mut self, now_ms: i64) -> Option<&PersonSocketAttachment> {
        if matches!(self, Self::Admitted(connection) if !connection.is_current(now_ms)) {
            *self = Self::Ended;
        }
        match self {
            Self::Admitted(connection) => Some(connection),
            Self::Ended => None,
        }
    }

    pub fn observe_revision(&mut self, revision: &PersonRevision) -> bool {
        if matches!(self, Self::Admitted(connection) if revision.supersedes(connection)) {
            *self = Self::Ended;
            return true;
        }
        false
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PersonRevision {
    Organization {
        organization: OrganizationId,
        revision: i64,
    },
    Person {
        organization: OrganizationId,
        person: PersonId,
        revision: i64,
    },
}

impl PersonRevision {
    pub fn supersedes(&self, facts: &PersonSocketAttachment) -> bool {
        match self {
            Self::Organization {
                organization,
                revision,
            } => organization == facts.organization() && *revision > facts.organization_revision(),
            Self::Person {
                organization,
                person,
                revision,
            } => {
                organization == facts.organization()
                    && person == facts.person()
                    && *revision > facts.person_revision()
            }
        }
    }
}
