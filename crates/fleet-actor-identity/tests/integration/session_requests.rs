//! Register requests and receipts the integration tests build and read.
use fleet_actor_identity::SessionCallOutcome;
use fleet_identity_protocol::{
    HarnessKind, PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, SessionCreator, SessionKind, SessionSecret,
};
use workspace_ids::{CentralSessionId, MachineId, SessionRef, WorkspaceId};

use super::fixtures::{Receipt, WORKSPACE, workspace};

/// The operator's Initial register of an ordinary session in `WORKSPACE`.
pub fn register(agent_session: &str) -> RegisterFleetSession {
    RegisterFleetSession {
        agent_session_id: agent_session.parse().unwrap(),
        workspace_id: Some(workspace(WORKSPACE)),
        agent_program: HarnessKind::Codex,
        session_kind: SessionKind::Ordinary {},
        creator: SessionCreator::RouterOperator {},
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    }
}

/// A delegate asked for by its parent with the parent's secret.
pub fn delegate(
    agent_session: &str,
    parent: &CentralSessionId,
    parent_secret: &SessionSecret,
    workspace_id: Option<WorkspaceId>,
) -> RegisterFleetSession {
    RegisterFleetSession {
        agent_session_id: agent_session.parse().unwrap(),
        workspace_id,
        agent_program: HarnessKind::Claude,
        session_kind: SessionKind::Delegate {
            parent: parent.clone(),
        },
        creator: SessionCreator::Session {
            session_id: parent.clone(),
            presented: PresentedSessionSecret::Secret {
                secret: parent_secret.clone(),
            },
        },
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    }
}

pub fn registered(receipt: Receipt) -> (CentralSessionId, SessionSecret) {
    let Receipt::Register(SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        secret,
        ..
    })) = receipt
    else {
        panic!("expected a registration, got {receipt:?}");
    };
    (central_session_id, secret)
}

pub(super) fn fixture_address(machine_id: &MachineId, agent_session_id: &str) -> SessionRef {
    SessionRef {
        machine_id: machine_id.clone(),
        session_id: agent_session_id.parse().unwrap(),
    }
}

pub fn answered_register(reply: RegisterFleetSessionReply) -> Receipt {
    Receipt::Register(SessionCallOutcome::Answered(reply))
}

pub fn presented(secret: &SessionSecret) -> PresentedSessionSecret {
    PresentedSessionSecret::Secret {
        secret: secret.clone(),
    }
}
