#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Pure three-checkpoint admission predicates and shared-thread invitation rules
//! (`workspace-collaboration/DEL-01`, `R1`, `R2`, `M1`, `sessions/D85`).
//!
//! Zero IO, zero ambient clocks. Every cross-workspace path checks BOTH live machine workspace
//! allowance (`sessions/D85`) AND live bilateral workspace collaboration (`D1`) independently.
use workspace_model::workspace_collaboration_wire::{
    CanonicalWorkspacePair, CollaborationCaller, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationState, WorkspacePairError,
};
use workspace_model::{PersonId, ThreadId, WorkspaceId};

/// Live per-machine allowance for one workspace (`sessions/D85`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum MachineWorkspaceAllowance {
    Active,
    Withdrawn,
}

/// Live bilateral collaboration state between two distinct workspaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum BilateralCollaborationStatus {
    Absent,
    State(WorkspaceCollaborationState),
}

impl BilateralCollaborationStatus {
    #[must_use]
    pub const fn is_active(self) -> bool {
        match self {
            Self::State(WorkspaceCollaborationState::Active) => true,
            Self::Absent
            | Self::State(
                WorkspaceCollaborationState::Proposed | WorkspaceCollaborationState::Revoked,
            ) => false,
        }
    }

    #[must_use]
    pub const fn from_option(state: Option<WorkspaceCollaborationState>) -> Self {
        match state {
            None => Self::Absent,
            Some(state) => Self::State(state),
        }
    }

    #[must_use]
    pub const fn into_option(self) -> Option<WorkspaceCollaborationState> {
        match self {
            Self::Absent => None,
            Self::State(state) => Some(state),
        }
    }
}

/// Resource visibility classification evaluated during `workspace_drain` notice fanout (`R1`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceResourceVisibility {
    InternalProject,
    InternalWorkLog,
    Thread {
        thread_id: ThreadId,
        invited_to_recipient_workspace: bool,
    },
}

/// Delivery scope evaluated at `mail_delivery_authority` (`M1`, `R2`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MailDeliveryScope {
    DirectMessage,
    SharedThreadNotice {
        thread_id: ThreadId,
        invitation_still_active: bool,
    },
}

/// Checkpoint 1 input: `direct_send_requests` enqueue admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectSendEnqueueCheck {
    pub sender_workspace_id: WorkspaceId,
    pub sender_allowance: MachineWorkspaceAllowance,
    pub recipient_workspace_id: WorkspaceId,
    pub recipient_allowance: MachineWorkspaceAllowance,
    pub bilateral_state: BilateralCollaborationStatus,
}

/// Why Checkpoint 1 refused enqueueing a direct send request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectSendEnqueueRefusal {
    SenderWorkspaceAllowanceWithdrawn,
    RecipientWorkspaceAllowanceWithdrawn,
    BilateralCollaborationInactive { state: BilateralCollaborationStatus },
}

/// Checkpoint 1 outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectSendEnqueueDecision {
    Admitted,
    Refused(DirectSendEnqueueRefusal),
}

/// Checkpoint 1 — `direct_send_requests` enqueue predicate.
#[must_use]
pub fn admit_direct_send_enqueue(check: &DirectSendEnqueueCheck) -> DirectSendEnqueueDecision {
    if check.sender_allowance == MachineWorkspaceAllowance::Withdrawn {
        return DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::SenderWorkspaceAllowanceWithdrawn,
        );
    }
    if check.recipient_allowance == MachineWorkspaceAllowance::Withdrawn {
        return DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::RecipientWorkspaceAllowanceWithdrawn,
        );
    }
    if check.sender_workspace_id == check.recipient_workspace_id {
        return DirectSendEnqueueDecision::Admitted;
    }
    if check.bilateral_state.is_active() {
        DirectSendEnqueueDecision::Admitted
    } else {
        DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                state: check.bilateral_state,
            },
        )
    }
}

/// Checkpoint 2 input: `workspace_drain` notice fanout admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceDrainNoticeCheck {
    pub source_workspace_id: WorkspaceId,
    pub recipient_workspace_id: WorkspaceId,
    pub recipient_allowance: MachineWorkspaceAllowance,
    pub bilateral_state: BilateralCollaborationStatus,
    pub resource: WorkspaceResourceVisibility,
}

/// Why Checkpoint 2 skipped fanning out a workspace notice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceDrainNoticeSkip {
    RecipientWorkspaceAllowanceWithdrawn,
    InternalProjectPrivate,
    InternalWorkLogPrivate,
    ThreadNotInvitedToWorkspace { thread_id: ThreadId },
    BilateralCollaborationInactive { state: BilateralCollaborationStatus },
}

/// Checkpoint 2 outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceDrainNoticeDecision {
    Fanout,
    Skip(WorkspaceDrainNoticeSkip),
}

/// Checkpoint 2 — `workspace_drain` notice fanout predicate.
/// Enforces private-by-default isolation for internal projects, internal work logs, and uninvited threads.
#[must_use]
pub fn admit_workspace_drain_notice(
    check: &WorkspaceDrainNoticeCheck,
) -> WorkspaceDrainNoticeDecision {
    if check.recipient_allowance == MachineWorkspaceAllowance::Withdrawn {
        return WorkspaceDrainNoticeDecision::Skip(
            WorkspaceDrainNoticeSkip::RecipientWorkspaceAllowanceWithdrawn,
        );
    }
    if check.source_workspace_id == check.recipient_workspace_id {
        return WorkspaceDrainNoticeDecision::Fanout;
    }
    match &check.resource {
        WorkspaceResourceVisibility::InternalProject => {
            WorkspaceDrainNoticeDecision::Skip(WorkspaceDrainNoticeSkip::InternalProjectPrivate)
        }
        WorkspaceResourceVisibility::InternalWorkLog => {
            WorkspaceDrainNoticeDecision::Skip(WorkspaceDrainNoticeSkip::InternalWorkLogPrivate)
        }
        WorkspaceResourceVisibility::Thread {
            thread_id,
            invited_to_recipient_workspace: false,
        } => WorkspaceDrainNoticeDecision::Skip(
            WorkspaceDrainNoticeSkip::ThreadNotInvitedToWorkspace {
                thread_id: thread_id.clone(),
            },
        ),
        WorkspaceResourceVisibility::Thread {
            invited_to_recipient_workspace: true,
            ..
        } => {
            if check.bilateral_state.is_active() {
                WorkspaceDrainNoticeDecision::Fanout
            } else {
                WorkspaceDrainNoticeDecision::Skip(
                    WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                        state: check.bilateral_state,
                    },
                )
            }
        }
    }
}

/// Checkpoint 3 input: `mail_delivery_authority` delivery admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MailDeliveryCheck {
    pub origin_workspace_id: WorkspaceId,
    pub recipient_workspace_id: WorkspaceId,
    pub recipient_allowance: MachineWorkspaceAllowance,
    pub bilateral_state: BilateralCollaborationStatus,
    pub scope: MailDeliveryScope,
}

/// Why Checkpoint 3 blocked delivery of an already-queued mail item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MailDeliveryBlock {
    RecipientWorkspaceAllowanceWithdrawn,
    BilateralCollaborationInactive { state: BilateralCollaborationStatus },
    SharedThreadInvitationRevoked { thread_id: ThreadId },
}

/// Checkpoint 3 outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MailDeliveryDecision {
    Deliver,
    Block(MailDeliveryBlock),
}

/// Checkpoint 3 — `mail_delivery_authority` delivery predicate.
#[must_use]
pub fn admit_mail_delivery(check: &MailDeliveryCheck) -> MailDeliveryDecision {
    if check.recipient_allowance == MachineWorkspaceAllowance::Withdrawn {
        return MailDeliveryDecision::Block(
            MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn,
        );
    }
    if check.origin_workspace_id == check.recipient_workspace_id {
        return MailDeliveryDecision::Deliver;
    }
    if !check.bilateral_state.is_active() {
        return MailDeliveryDecision::Block(MailDeliveryBlock::BilateralCollaborationInactive {
            state: check.bilateral_state,
        });
    }
    match &check.scope {
        MailDeliveryScope::DirectMessage => MailDeliveryDecision::Deliver,
        MailDeliveryScope::SharedThreadNotice {
            thread_id,
            invitation_still_active: false,
        } => MailDeliveryDecision::Block(MailDeliveryBlock::SharedThreadInvitationRevoked {
            thread_id: thread_id.clone(),
        }),
        MailDeliveryScope::SharedThreadNotice {
            invitation_still_active: true,
            ..
        } => MailDeliveryDecision::Deliver,
    }
}

/// Input for explicit shared-thread invitation admission (`R1`, `R2`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SharedThreadInvitationCheck {
    pub caller: CollaborationCaller,
    pub host_workspace_id: WorkspaceId,
    pub thread_workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    pub invited_workspace_id: WorkspaceId,
    pub bilateral_state: BilateralCollaborationStatus,
    pub already_invited: bool,
}

/// Outcome of shared-thread invitation admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SharedThreadInvitationDecision {
    Admitted { invited_by_person_id: PersonId },
    Refused(WorkspaceCollaborationRefusal),
}

/// Pure shared-thread invitation admission rule:
/// requires `Person` caller, distinct host/invited workspaces, thread owned by host workspace,
/// active bilateral collaboration, and no duplicate invitation.
#[must_use]
pub fn admit_shared_thread_invitation(
    check: &SharedThreadInvitationCheck,
) -> SharedThreadInvitationDecision {
    let person_id = match &check.caller {
        CollaborationCaller::Person { person_id } => person_id.clone(),
        CollaborationCaller::Session { .. } => {
            return SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::PersonCallerRequired {},
            );
        }
    };

    let pair = match CanonicalWorkspacePair::new(
        check.host_workspace_id.clone(),
        check.invited_workspace_id.clone(),
    ) {
        Ok(pair) => pair,
        Err(WorkspacePairError::SameWorkspace | WorkspacePairError::NonCanonicalOrder) => {
            return SharedThreadInvitationDecision::Refused(
                WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                    workspace_id: check.host_workspace_id.clone(),
                },
            );
        }
    };

    if check.thread_workspace_id != check.host_workspace_id {
        return SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::ThreadNotInHostWorkspace {
                host_workspace_id: check.host_workspace_id.clone(),
                thread_id: check.thread_id.clone(),
            },
        );
    }

    if !check.bilateral_state.is_active() {
        return SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::CollaborationNotActive {
                workspace_a_id: pair.workspace_a_id().clone(),
                workspace_b_id: pair.workspace_b_id().clone(),
                state: check.bilateral_state.into_option(),
            },
        );
    }

    if check.already_invited {
        return SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::SharedThreadAlreadyInvited {
                thread_id: check.thread_id.clone(),
                invited_workspace_id: check.invited_workspace_id.clone(),
            },
        );
    }

    SharedThreadInvitationDecision::Admitted {
        invited_by_person_id: person_id,
    }
}

#[cfg(test)]
#[path = "workspace_collaboration_checkpoints_test.rs"]
mod tests;
