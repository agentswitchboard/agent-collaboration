#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Pure domain rules for first-class Workspace bots (`actor_workspace_bots`), isolated
//! internal bot sessions, shared workspace-boundary & bilateral 3-checkpoint enforcement, and
//! workspace-anchored approval provenance (`workspace-collaboration/DEL-02`, `R3`, `M2`, `D2`).
//!
//! Zero IO, zero ambient clocks. Boundary checks delegate directly to
//! `workspace_collaboration_checkpoints` so Workspace bots obey the exact same home-workspace
//! and bilateral `W <-> W2` rules as `actor_machine_sessions`.
use crate::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueCheck, DirectSendEnqueueDecision,
    MachineWorkspaceAllowance, MailDeliveryCheck, MailDeliveryDecision, MailDeliveryScope,
    WorkspaceDrainNoticeCheck, WorkspaceDrainNoticeDecision, WorkspaceResourceVisibility,
    admit_direct_send_enqueue, admit_mail_delivery, admit_workspace_drain_notice,
};
use workspace_model::workspace_bot_wire::{
    BotApprovalProvenanceView, BotApprovalState, BotHarnessSubmission, BotInternalSessionState,
    BotInternalSessionView, WorkspaceBotHarnessKind, WorkspaceBotRefusal, WorkspaceBotState,
    WorkspaceBotView,
};
use workspace_model::workspace_collaboration_wire::CollaborationCaller;
use workspace_model::{
    ApprovalRequestId, BotSessionId, PersonId, PostText, ResourceName, Timestamp, WorkspaceBotId,
    WorkspaceId,
};

/// Validated inputs accepted for registering one single-home Workspace bot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedBotRegistration {
    pub registered_by_person_id: PersonId,
    pub home_workspace_id: WorkspaceId,
    pub harness_kind: WorkspaceBotHarnessKind,
}

/// Pure single-home registration rule (`R3`, `D2`):
/// - Caller MUST be `CollaborationCaller::Person`.
/// - Harness MUST be an internal Workspace bot harness (`PiDurable` or `OssHarness`);
///   `ExternalWebhook` is refused explicitly with `ExternalWebhookBotNotAllowed`.
/// - `home_workspaces` MUST contain strictly one workspace (`0` -> `HomeWorkspaceRequired`,
///   `>= 2` -> `MultipleHomeWorkspacesNotAllowed`).
pub fn validate_workspace_bot_registration(
    caller: &CollaborationCaller,
    home_workspaces: &[WorkspaceId],
    harness_kind: BotHarnessSubmission,
) -> Result<ValidatedBotRegistration, WorkspaceBotRefusal> {
    let registered_by_person_id = match caller {
        CollaborationCaller::Person { person_id } => person_id.clone(),
        CollaborationCaller::Session { .. } => {
            return Err(WorkspaceBotRefusal::PersonCallerRequired {});
        }
    };

    let harness_kind = match harness_kind {
        BotHarnessSubmission::PiDurable => WorkspaceBotHarnessKind::PiDurable,
        BotHarnessSubmission::OssHarness => WorkspaceBotHarnessKind::OssHarness,
        BotHarnessSubmission::ExternalWebhook => {
            return Err(WorkspaceBotRefusal::ExternalWebhookBotNotAllowed {});
        }
    };

    let home_workspace_id = match home_workspaces {
        [] => return Err(WorkspaceBotRefusal::HomeWorkspaceRequired {}),
        [only] => only.clone(),
        many => {
            return Err(WorkspaceBotRefusal::MultipleHomeWorkspacesNotAllowed {
                count: u32::try_from(many.len()).unwrap_or(u32::MAX),
            });
        }
    };

    Ok(ValidatedBotRegistration {
        registered_by_person_id,
        home_workspace_id,
        harness_kind,
    })
}

/// Construct the initial `Active` view for a newly validated Workspace bot.
#[must_use]
pub fn build_registered_workspace_bot(
    bot_id: WorkspaceBotId,
    registration: &ValidatedBotRegistration,
    display_name: ResourceName,
    at: Timestamp,
) -> WorkspaceBotView {
    WorkspaceBotView::new_active(
        bot_id,
        registration.home_workspace_id.clone(),
        display_name,
        registration.harness_kind,
        registration.registered_by_person_id.clone(),
        at,
    )
}

/// Transition an `Active` Workspace bot to `Revoked`; refuses non-person callers or already-revoked bots.
pub fn apply_workspace_bot_revocation(
    caller: &CollaborationCaller,
    existing: &WorkspaceBotView,
    at: Timestamp,
) -> Result<WorkspaceBotView, WorkspaceBotRefusal> {
    let revoked_by_person_id = match caller {
        CollaborationCaller::Person { person_id } => person_id.clone(),
        CollaborationCaller::Session { .. } => {
            return Err(WorkspaceBotRefusal::PersonCallerRequired {});
        }
    };
    match existing.state() {
        WorkspaceBotState::Revoked => {
            return Err(WorkspaceBotRefusal::BotAlreadyRevoked {
                bot_id: existing.bot_id().clone(),
            });
        }
        WorkspaceBotState::Active => {}
    }
    Ok(existing.into_revoked(revoked_by_person_id, at))
}

/// Start an isolated internal session for an `Active` Workspace bot (strictly outside `actor_machine_sessions`).
pub fn start_workspace_bot_internal_session(
    bot: &WorkspaceBotView,
    bot_session_id: BotSessionId,
    at: Timestamp,
) -> Result<BotInternalSessionView, WorkspaceBotRefusal> {
    if bot.state() != WorkspaceBotState::Active {
        return Err(WorkspaceBotRefusal::BotNotActive {
            bot_id: bot.bot_id().clone(),
            state: bot.state(),
        });
    }
    Ok(BotInternalSessionView::new_active(
        bot_session_id,
        bot.bot_id().clone(),
        bot.workspace_id().clone(),
        at,
    ))
}

/// End an owned `Active` internal session for a Workspace bot.
pub fn end_workspace_bot_internal_session(
    bot_id: &WorkspaceBotId,
    existing: &BotInternalSessionView,
    at: Timestamp,
) -> Result<BotInternalSessionView, WorkspaceBotRefusal> {
    if existing.bot_id() != bot_id {
        return Err(WorkspaceBotRefusal::BotSessionNotOwnedByBot {
            bot_id: bot_id.clone(),
            bot_session_id: existing.bot_session_id().clone(),
        });
    }
    if existing.state() == BotInternalSessionState::Ended {
        return Err(WorkspaceBotRefusal::BotSessionAlreadyEnded {
            bot_session_id: existing.bot_session_id().clone(),
        });
    }
    Ok(existing.into_ended(at))
}

/// Build a workspace-anchored Workspace-bot approval provenance record (`M2`):
/// requires `Active` bot (and owned `Active` internal session when supplied), emitting
/// `origin_kind = ApprovalOriginKind::WorkspaceBot`, `workspace_id = bot.workspace_id()`,
/// and `machine_id = None`.
pub fn build_workspace_bot_approval_provenance(
    bot: &WorkspaceBotView,
    internal_session: Option<&BotInternalSessionView>,
    approval_request_id: ApprovalRequestId,
    summary: PostText,
    at: Timestamp,
) -> Result<BotApprovalProvenanceView, WorkspaceBotRefusal> {
    if bot.state() != WorkspaceBotState::Active {
        return Err(WorkspaceBotRefusal::BotNotActive {
            bot_id: bot.bot_id().clone(),
            state: bot.state(),
        });
    }
    let bot_session_id = match internal_session {
        None => None,
        Some(session) => {
            if session.bot_id() != bot.bot_id() {
                return Err(WorkspaceBotRefusal::BotSessionNotOwnedByBot {
                    bot_id: bot.bot_id().clone(),
                    bot_session_id: session.bot_session_id().clone(),
                });
            }
            if session.state() != BotInternalSessionState::Active {
                return Err(WorkspaceBotRefusal::BotSessionNotActive {
                    bot_session_id: session.bot_session_id().clone(),
                    state: session.state(),
                });
            }
            Some(session.bot_session_id().clone())
        }
    };
    Ok(BotApprovalProvenanceView::new_workspace_bot(
        approval_request_id,
        bot.bot_id().clone(),
        bot_session_id,
        bot.workspace_id().clone(),
        summary,
        BotApprovalState::Waiting,
        at,
    ))
}

/// Map a Workspace bot's live `Active`/`Revoked` state onto the shared checkpoint allowance enum.
#[must_use]
pub const fn bot_state_as_allowance(state: WorkspaceBotState) -> MachineWorkspaceAllowance {
    match state {
        WorkspaceBotState::Active => MachineWorkspaceAllowance::Active,
        WorkspaceBotState::Revoked => MachineWorkspaceAllowance::Withdrawn,
    }
}

/// Shared workspace-access check for a Workspace bot targeting a workspace `target_workspace_id`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceBotWorkspaceAccessCheck {
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: WorkspaceBotState,
    pub target_workspace_id: WorkspaceId,
    pub bilateral_state: BilateralCollaborationStatus,
}

/// Admit whether a Workspace bot may access `target_workspace_id` (home `W` when `Active`,
/// or peer `W2` only while both bot is `Active` and bilateral `W <-> W2` is `Active`).
/// Delegates directly to `admit_direct_send_enqueue`.
#[must_use]
pub fn admit_workspace_bot_workspace_access(
    check: &WorkspaceBotWorkspaceAccessCheck,
) -> DirectSendEnqueueDecision {
    admit_direct_send_enqueue(&DirectSendEnqueueCheck {
        sender_workspace_id: check.bot_home_workspace_id.clone(),
        sender_allowance: bot_state_as_allowance(check.bot_state),
        recipient_workspace_id: check.target_workspace_id.clone(),
        recipient_allowance: MachineWorkspaceAllowance::Active,
        bilateral_state: check.bilateral_state,
    })
}

/// Checkpoint 1 input for a Workspace bot participating in direct send enqueue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceBotDirectSendCheck {
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: WorkspaceBotState,
    pub peer_workspace_id: WorkspaceId,
    pub peer_allowance: MachineWorkspaceAllowance,
    pub bilateral_state: BilateralCollaborationStatus,
}

/// Checkpoint 1 for Workspace bots — delegates directly to `admit_direct_send_enqueue`.
#[must_use]
pub fn admit_workspace_bot_direct_send(
    check: &WorkspaceBotDirectSendCheck,
) -> DirectSendEnqueueDecision {
    admit_direct_send_enqueue(&DirectSendEnqueueCheck {
        sender_workspace_id: check.bot_home_workspace_id.clone(),
        sender_allowance: bot_state_as_allowance(check.bot_state),
        recipient_workspace_id: check.peer_workspace_id.clone(),
        recipient_allowance: check.peer_allowance,
        bilateral_state: check.bilateral_state,
    })
}

/// Checkpoint 2 input for a Workspace bot receiving a workspace notice fanout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceBotNoticeCheck {
    pub source_workspace_id: WorkspaceId,
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: WorkspaceBotState,
    pub bilateral_state: BilateralCollaborationStatus,
    pub resource: WorkspaceResourceVisibility,
}

/// Checkpoint 2 for Workspace bots — delegates directly to `admit_workspace_drain_notice`.
#[must_use]
pub fn admit_workspace_bot_notice_fanout(
    check: &WorkspaceBotNoticeCheck,
) -> WorkspaceDrainNoticeDecision {
    admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
        source_workspace_id: check.source_workspace_id.clone(),
        recipient_workspace_id: check.bot_home_workspace_id.clone(),
        recipient_allowance: bot_state_as_allowance(check.bot_state),
        bilateral_state: check.bilateral_state,
        resource: check.resource.clone(),
    })
}

/// Checkpoint 3 input for delivering an in-flight mail item to a Workspace bot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceBotMailDeliveryCheck {
    pub origin_workspace_id: WorkspaceId,
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: WorkspaceBotState,
    pub bilateral_state: BilateralCollaborationStatus,
    pub scope: MailDeliveryScope,
}

/// Checkpoint 3 for Workspace bots — delegates directly to `admit_mail_delivery`.
#[must_use]
pub fn admit_workspace_bot_mail_delivery(
    check: &WorkspaceBotMailDeliveryCheck,
) -> MailDeliveryDecision {
    admit_mail_delivery(&MailDeliveryCheck {
        origin_workspace_id: check.origin_workspace_id.clone(),
        recipient_workspace_id: check.bot_home_workspace_id.clone(),
        recipient_allowance: bot_state_as_allowance(check.bot_state),
        bilateral_state: check.bilateral_state,
        scope: check.scope.clone(),
    })
}

#[cfg(test)]
#[path = "workspace_bot_rules_test.rs"]
mod tests;
