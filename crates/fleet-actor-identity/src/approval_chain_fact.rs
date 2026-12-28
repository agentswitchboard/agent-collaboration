//! Session-owned facts used to follow an approval's parent chain.
use central_storage::StoreFailure;
use fleet_identity_protocol::SessionKind;
use workspace_ids::CentralSessionId;

use crate::{RegisteredSession, ScopedSession, SessionState};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalChainSession {
    Live {
        scope: ScopedSession,
        parent: Option<CentralSessionId>,
    },
    Ended {
        scope: ScopedSession,
        parent: Option<CentralSessionId>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ApprovalChainFailure {
    #[error("the recorded approval session is missing")]
    Missing,
    #[error(transparent)]
    Store(#[from] StoreFailure),
}

impl ApprovalChainSession {
    pub(crate) fn from_state(state: SessionState) -> Result<Self, ApprovalChainFailure> {
        match state {
            SessionState::Active(session) | SessionState::Detached { session, .. } => {
                let (scope, parent) = recorded_chain_member(session);
                Ok(Self::Live { scope, parent })
            }
            SessionState::Closed { session, .. } | SessionState::Ended { session, .. } => {
                let (scope, parent) = recorded_chain_member(session);
                Ok(Self::Ended { scope, parent })
            }
            SessionState::Missing => Err(ApprovalChainFailure::Missing),
        }
    }
}

fn recorded_chain_member(session: RegisteredSession) -> (ScopedSession, Option<CentralSessionId>) {
    let launch = session.launch;
    let attachment = session.attachment;
    let parent = match launch.kind {
        SessionKind::Ordinary {} => None,
        SessionKind::Delegate { parent } => Some(parent),
    };
    let scope = ScopedSession {
        machine_id: attachment.machine_id,
        enrollment_id: attachment.enrollment_id,
        session_id: launch.session_id,
    };
    (scope, parent)
}
