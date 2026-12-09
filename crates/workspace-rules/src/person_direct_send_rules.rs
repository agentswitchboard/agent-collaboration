//! A signed-in person's private nudge to one agent session
//! (`workspaces-boards-and-nudge/DEL-BN-1`, R1, R2).
//!
//! Checkpoint 1 admits the send: the person uses the workspace's Board, the
//! session's home is that workspace, and the session's machine is allowed into
//! it. Checkpoint 3 admits each delivery attempt again from live state, so a
//! membership or allowance withdrawn after the send stops the message.
use crate::workspace_collaboration_checkpoints::MachineWorkspaceAllowance;
use workspace_model::WorkspaceId;

/// Live facts Checkpoint 1 decides a person's nudge from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonDirectSendCheck {
    /// The workspace the person names for the nudge.
    pub nudge_workspace_id: WorkspaceId,
    /// The person's active role in that workspace grants `useBoard`.
    pub sender_uses_board: bool,
    /// The target session's home workspace, when it is registered.
    pub recipient_home_workspace_id: Option<WorkspaceId>,
    /// The target machine's allowance into the nudge workspace.
    pub recipient_allowance: MachineWorkspaceAllowance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersonDirectSendDecision {
    Admitted,
    NotPermitted,
    /// No such registered session, or its home is another workspace.
    UnknownSession,
    MachineNotAllowed,
}

/// Permission first, so a person outside the workspace learns nothing about
/// its sessions or machines.
#[must_use]
pub fn admit_person_direct_send(check: &PersonDirectSendCheck) -> PersonDirectSendDecision {
    if !check.sender_uses_board {
        return PersonDirectSendDecision::NotPermitted;
    }
    if check.recipient_home_workspace_id.as_ref() != Some(&check.nudge_workspace_id) {
        return PersonDirectSendDecision::UnknownSession;
    }
    match check.recipient_allowance {
        MachineWorkspaceAllowance::Active => PersonDirectSendDecision::Admitted,
        MachineWorkspaceAllowance::Withdrawn => PersonDirectSendDecision::MachineNotAllowed,
    }
}

/// Live facts Checkpoint 3 decides one delivery of a person's direct message
/// from, in the recipient session's home workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PersonMailDeliveryCheck {
    /// The sending person still uses the recipient workspace's Board.
    pub sender_uses_board: bool,
    pub recipient_allowance: MachineWorkspaceAllowance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersonMailDeliveryDecision {
    Deliver,
    /// The sender's membership no longer grants `useBoard`.
    SenderNoLongerPermitted,
    /// The recipient machine's allowance was withdrawn.
    MachineNotAllowed,
}

#[must_use]
pub fn admit_person_mail_delivery(check: &PersonMailDeliveryCheck) -> PersonMailDeliveryDecision {
    if !check.sender_uses_board {
        return PersonMailDeliveryDecision::SenderNoLongerPermitted;
    }
    match check.recipient_allowance {
        MachineWorkspaceAllowance::Active => PersonMailDeliveryDecision::Deliver,
        MachineWorkspaceAllowance::Withdrawn => PersonMailDeliveryDecision::MachineNotAllowed,
    }
}

#[cfg(test)]
#[path = "person_direct_send_rules_test.rs"]
mod tests;
