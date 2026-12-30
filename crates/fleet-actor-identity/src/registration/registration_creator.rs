use super::{AdmittedCreator, RecordedSessionCreator, RegisterSessionRefusal, SessionKind};
impl AdmittedCreator {
    pub(super) fn identity(&self) -> RecordedSessionCreator {
        match self {
            Self::Operator => RecordedSessionCreator::Operator,
            Self::CentralOwnerGrant(person, _) => RecordedSessionCreator::Person(person.clone()),
            Self::AdmissionApproval(usable) => {
                RecordedSessionCreator::Person(usable.approver.clone())
            }
            Self::Session(session) | Self::CentralParentGrant(session, ..) => {
                RecordedSessionCreator::Session(session.launch.session_id.clone())
            }
        }
    }

    // Temporary rule (Owner, 2 Nov 2026, sessions/R49): for now, any proven live ordinary
    // session may create an ordinary session in its own workspace on any enrolled machine
    // allowed in that workspace without an approval step. Do not assume this policy is permanent.
    pub(super) fn allows(&self, proposed: &SessionKind) -> Result<(), RegisterSessionRefusal> {
        if let Self::CentralParentGrant(_, _, kind) = self
            && !kind.matches(proposed)
        {
            return Err(RegisterSessionRefusal::CreatorNotAllowed {});
        }
        match (self, proposed) {
            (
                Self::Session(creator) | Self::CentralParentGrant(creator, ..),
                SessionKind::Ordinary {},
            ) if matches!(creator.launch.kind, SessionKind::Ordinary {}) => Ok(()),
            (Self::Session(_) | Self::CentralParentGrant(..), SessionKind::Ordinary {}) => {
                Err(RegisterSessionRefusal::CreatorNotAllowed {})
            }
            (
                Self::Operator | Self::CentralOwnerGrant(..) | Self::AdmissionApproval(_),
                SessionKind::Ordinary {},
            ) => Ok(()),
            (
                Self::Session(creator) | Self::CentralParentGrant(creator, ..),
                SessionKind::Delegate { parent },
            ) if parent == &creator.launch.session_id => Ok(()),
            (
                Self::Operator
                | Self::Session(_)
                | Self::CentralOwnerGrant(..)
                | Self::CentralParentGrant(..)
                | Self::AdmissionApproval(_),
                SessionKind::Delegate { .. },
            ) => Err(RegisterSessionRefusal::ParentNotValid {}),
        }
    }
}
