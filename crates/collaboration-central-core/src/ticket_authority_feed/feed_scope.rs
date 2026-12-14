//! Which committed authority changes one subscriber receives, and how each becomes a wire delta.
//!
//! A Router's machine feed carries the organization, the allowances of its machine, every
//! membership in a workspace the machine is or was allowed into, and the Sign-in floor of every
//! person those memberships name. A daemon's person feed carries the organization, that one
//! person's floor and memberships, and the target machine's allowances into workspaces that
//! person is or was a member of. Nothing else is ever sent, so one subscriber never sees another
//! machine's allowances or another person's floors, and unrelated changes never take a
//! `stream_seq`. When a change brings a workspace or person into scope, the tracker asks for the
//! values the subscriber does not yet hold.

use central_link_protocol::ticket_authority_feed::{AuthorityDelta, AuthorityFloor};
use fleet_signin::revocation_log::{
    AllowanceAuthorityChange, AllowanceAuthorityState, CentralRevocationEvent,
    MembershipAuthorityChange, OrganizationFloorAuthorityState, PersonFloorAuthorityState,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use workspace_ids::{MachineId, PersonId, TicketSigningKeyId, WorkspaceId};

/// A Router replaces its physical link to resync its one machine feed.
pub const MAX_MACHINE_SESSIONS_PER_SOCKET: usize = 1;
/// A daemon can follow several machines on one person link.
pub const MAX_PERSON_SESSIONS_PER_SOCKET: usize = 16;

/// Whose tickets one subscriber verifies.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum TicketAuthorityScope {
    /// A Router's machine link: every member person's tickets for this machine.
    Machine { machine: MachineId },
    /// A daemon's person link: one person's tickets for one target machine.
    PersonOnMachine {
        person: PersonId,
        machine: MachineId,
    },
}

impl TicketAuthorityScope {
    #[must_use]
    pub const fn max_sessions_per_socket(&self) -> usize {
        match self {
            Self::Machine { .. } => MAX_MACHINE_SESSIONS_PER_SOCKET,
            Self::PersonOnMachine { .. } => MAX_PERSON_SESSIONS_PER_SOCKET,
        }
    }
}

/// One thing a projected change asks the session to send or to read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScopeStep {
    Push(AuthorityDelta),
    /// A workspace entered scope; send what the subscriber needs of it.
    ExpandWorkspace(WorkspaceId),
    /// A person entered a machine feed's scope; send their Sign-in floor.
    ExpandPerson(PersonId),
}

/// The scope's running membership: which workspaces and persons it has sent values for.
pub(crate) struct ScopeTracker {
    scope: TicketAuthorityScope,
    workspaces: BTreeSet<WorkspaceId>,
    persons: BTreeSet<PersonId>,
}

pub(crate) fn membership_floor(change: &MembershipAuthorityChange) -> AuthorityFloor {
    AuthorityFloor::Membership {
        person_id: change.person_id.clone(),
        workspace_id: change.workspace_id.clone(),
        workspace_auth_epoch: change.workspace_auth_epoch,
        reads_sessions: change.reads_sessions(),
    }
}

pub(crate) fn allowance_floor(change: &AllowanceAuthorityChange) -> AuthorityFloor {
    AuthorityFloor::Allowance {
        workspace_id: change.workspace_id.clone(),
        allowance_generation: change.allowance_generation,
        active: change.state == AllowanceAuthorityState::Active,
    }
}

fn floor(floor: AuthorityFloor) -> ScopeStep {
    ScopeStep::Push(AuthorityDelta::Floor { floor })
}

fn key(kid: &str) -> Option<TicketSigningKeyId> {
    kid.parse().ok()
}

impl ScopeTracker {
    pub(crate) fn new(scope: TicketAuthorityScope) -> Self {
        let persons = match &scope {
            TicketAuthorityScope::PersonOnMachine { person, .. } => {
                BTreeSet::from([person.clone()])
            }
            TicketAuthorityScope::Machine { .. } => BTreeSet::new(),
        };
        Self {
            scope,
            workspaces: BTreeSet::new(),
            persons,
        }
    }

    pub(crate) fn scope(&self) -> &TicketAuthorityScope {
        &self.scope
    }

    /// Records a workspace the snapshot already sent values for.
    pub(crate) fn hold_workspace(&mut self, workspace: WorkspaceId) {
        self.workspaces.insert(workspace);
    }

    /// Records a person the snapshot already sent a floor for.
    pub(crate) fn hold_person(&mut self, person: PersonId) {
        self.persons.insert(person);
    }

    /// Projects one committed change onto this scope. An unrelated change projects to nothing.
    pub(crate) fn project(&mut self, event: &CentralRevocationEvent) -> Vec<ScopeStep> {
        match event {
            CentralRevocationEvent::TicketKeyStaged {
                kid,
                public_key_b64url,
            } => key(kid)
                .map(|kid| {
                    ScopeStep::Push(AuthorityDelta::TicketKeyStaged {
                        kid,
                        public_key: public_key_b64url.clone(),
                    })
                })
                .into_iter()
                .collect(),
            CentralRevocationEvent::TicketKeyActivated { kid } => key(kid)
                .map(|kid| ScopeStep::Push(AuthorityDelta::TicketKeyActivated { kid }))
                .into_iter()
                .collect(),
            CentralRevocationEvent::TicketKeyGraced { kid } => key(kid)
                .map(|kid| ScopeStep::Push(AuthorityDelta::TicketKeyGraced { kid }))
                .into_iter()
                .collect(),
            CentralRevocationEvent::TicketKeyRetired { kid } => key(kid)
                .map(|kid| ScopeStep::Push(AuthorityDelta::TicketKeyRetired { kid }))
                .into_iter()
                .collect(),
            CentralRevocationEvent::TicketKeyRevoked { kid } => key(kid)
                .map(|kid| ScopeStep::Push(AuthorityDelta::TicketKeyRevoked { kid }))
                .into_iter()
                .collect(),
            CentralRevocationEvent::OrganizationFloorChanged(change) => {
                vec![floor(AuthorityFloor::Organization {
                    revision: change.minimum_revision,
                    admits: change.state == OrganizationFloorAuthorityState::Active,
                })]
            }
            CentralRevocationEvent::PersonFloorChanged(change) => {
                if self.persons.contains(&change.person_id) {
                    vec![floor(AuthorityFloor::Person {
                        person_id: change.person_id.clone(),
                        revision: change.minimum_revision,
                        admits: change.state == PersonFloorAuthorityState::Active,
                    })]
                } else {
                    Vec::new()
                }
            }
            CentralRevocationEvent::MembershipChanged(change) => self.project_membership(change),
            CentralRevocationEvent::AllowanceChanged(change) => self.project_allowance(change),
        }
    }

    fn project_membership(&mut self, change: &MembershipAuthorityChange) -> Vec<ScopeStep> {
        match &self.scope {
            TicketAuthorityScope::Machine { .. } => {
                if !self.workspaces.contains(&change.workspace_id) {
                    return Vec::new();
                }
                let mut steps = Vec::new();
                if self.persons.insert(change.person_id.clone()) {
                    steps.push(ScopeStep::ExpandPerson(change.person_id.clone()));
                }
                steps.push(floor(membership_floor(change)));
                steps
            }
            TicketAuthorityScope::PersonOnMachine { person, .. } => {
                if &change.person_id != person {
                    return Vec::new();
                }
                let mut steps = vec![floor(membership_floor(change))];
                if self.workspaces.insert(change.workspace_id.clone()) {
                    steps.push(ScopeStep::ExpandWorkspace(change.workspace_id.clone()));
                }
                steps
            }
        }
    }

    fn project_allowance(&mut self, change: &AllowanceAuthorityChange) -> Vec<ScopeStep> {
        let machine = match &self.scope {
            TicketAuthorityScope::Machine { machine }
            | TicketAuthorityScope::PersonOnMachine { machine, .. } => machine,
        };
        if &change.machine_id != machine {
            return Vec::new();
        }
        match &self.scope {
            TicketAuthorityScope::Machine { .. } => {
                let mut steps = vec![floor(allowance_floor(change))];
                if self.workspaces.insert(change.workspace_id.clone()) {
                    steps.push(ScopeStep::ExpandWorkspace(change.workspace_id.clone()));
                }
                steps
            }
            TicketAuthorityScope::PersonOnMachine { .. } => {
                if self.workspaces.contains(&change.workspace_id) {
                    vec![floor(allowance_floor(change))]
                } else {
                    Vec::new()
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "feed_scope_test.rs"]
mod tests;
