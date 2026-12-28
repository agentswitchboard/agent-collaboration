//! The caller has already proved its identity on the admitting link.
use crate::RecordedSessionCreator;
use workspace_ids::{CentralSessionId, PersonId};

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum SessionCloseAuthority {
    Person { person_id: PersonId },
    RouterOperator,
    Session { actor_id: CentralSessionId },
}

impl SessionCloseAuthority {
    pub fn permits(&self, creator: &RecordedSessionCreator) -> bool {
        match self {
            Self::Person { .. } | Self::RouterOperator => true,
            Self::Session { actor_id } => {
                matches!(creator, RecordedSessionCreator::Session(parent) if actor_id==parent)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteControlAction {
    Close,
    Reopen,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemoteControlDecision {
    Saved {
        session_id: CentralSessionId,
        enrollment_id: fleet_identity_protocol::EnrollmentId,
        closed_at: Option<fleet_identity_protocol::SessionTime>,
    },
    NotAuthorized,
    CrossWorkspaceDenied,
    NotFound,
    SessionEnded,
}

#[cfg(test)]
#[path = "session_close_authority_test.rs"]
mod tests;
