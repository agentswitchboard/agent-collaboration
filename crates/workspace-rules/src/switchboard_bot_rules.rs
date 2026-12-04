#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Pure domain rules for first-class Switchboard bots (`actor_switchboard_bots`), isolated
//! internal bot sessions, shared workspace-boundary & bilateral 3-checkpoint enforcement, and
//! workspace-anchored approval provenance (`workspace-collaboration/DEL-02`, `R3`, `M2`, `D2`).
//!
//! Zero IO, zero ambient clocks. Boundary checks delegate directly to
//! `workspace_collaboration_checkpoints` so Switchboard bots obey the exact same home-workspace
//! and bilateral `W <-> W2` rules as `actor_machine_sessions`.
use crate::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueCheck, DirectSendEnqueueDecision,
    MachineWorkspaceAllowance, MailDeliveryCheck, MailDeliveryDecision, MailDeliveryScope,
    WorkspaceDrainNoticeCheck, WorkspaceDrainNoticeDecision, WorkspaceResourceVisibility,
    admit_direct_send_enqueue, admit_mail_delivery, admit_workspace_drain_notice,
};
use workspace_model::switchboard_bot_wire::{
    BotApprovalProvenanceView, BotApprovalState, BotHarnessSubmission, BotInternalSessionState,
    BotInternalSessionView, SwitchboardBotHarnessKind, SwitchboardBotRefusal, SwitchboardBotState,
    SwitchboardBotView,
};
use workspace_model::workspace_collaboration_wire::CollaborationCaller;
use workspace_model::{
    ApprovalRequestId, BotSessionId, PersonId, PostText, ResourceName, SwitchboardBotId, Timestamp,
    WorkspaceId,
};

/// Validated inputs accepted for registering one single-home Switchboard bot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedBotRegistration {
    pub registered_by_person_id: PersonId,
    pub home_workspace_id: WorkspaceId,
    pub harness_kind: SwitchboardBotHarnessKind,
}

/// Pure single-home registration rule (`R3`, `D2`):
/// - Caller MUST be `CollaborationCaller::Person`.
/// - Harness MUST be an internal Switchboard harness (`PiDurable` or `OssHarness`);
///   `ExternalWebhook` is refused explicitly with `ExternalWebhookBotNotAllowed`.
/// - `home_workspaces` MUST contain strictly one workspace (`0` -> `HomeWorkspaceRequired`,
///   `>= 2` -> `MultipleHomeWorkspacesNotAllowed`).
pub fn validate_switchboard_bot_registration(
    caller: &CollaborationCaller,
    home_workspaces: &[WorkspaceId],
    harness_kind: BotHarnessSubmission,
) -> Result<ValidatedBotRegistration, SwitchboardBotRefusal> {
    let registered_by_person_id = match caller {
        CollaborationCaller::Person { person_id } => person_id.clone(),
        CollaborationCaller::Session { .. } => {
            return Err(SwitchboardBotRefusal::PersonCallerRequired {});
        }
    };

    let harness_kind = match harness_kind {
        BotHarnessSubmission::PiDurable => SwitchboardBotHarnessKind::PiDurable,
        BotHarnessSubmission::OssHarness => SwitchboardBotHarnessKind::OssHarness,
        BotHarnessSubmission::ExternalWebhook => {
            return Err(SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {});
        }
    };

    let home_workspace_id = match home_workspaces {
        [] => return Err(SwitchboardBotRefusal::HomeWorkspaceRequired {}),
        [only] => only.clone(),
        many => {
            return Err(SwitchboardBotRefusal::MultipleHomeWorkspacesNotAllowed {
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

/// Construct the initial `Active` view for a newly validated Switchboard bot.
#[must_use]
pub fn build_registered_switchboard_bot(
    bot_id: SwitchboardBotId,
    registration: &ValidatedBotRegistration,
    display_name: ResourceName,
    at: Timestamp,
) -> SwitchboardBotView {
    SwitchboardBotView::new_active(
        bot_id,
        registration.home_workspace_id.clone(),
        display_name,
        registration.harness_kind,
        registration.registered_by_person_id.clone(),
        at,
    )
}

/// Transition an `Active` Switchboard bot to `Revoked`; refuses non-person callers or already-revoked bots.
pub fn apply_switchboard_bot_revocation(
    caller: &CollaborationCaller,
    existing: &SwitchboardBotView,
    at: Timestamp,
) -> Result<SwitchboardBotView, SwitchboardBotRefusal> {
    let revoked_by_person_id = match caller {
        CollaborationCaller::Person { person_id } => person_id.clone(),
        CollaborationCaller::Session { .. } => {
            return Err(SwitchboardBotRefusal::PersonCallerRequired {});
        }
    };
    match existing.state() {
        SwitchboardBotState::Revoked => {
            return Err(SwitchboardBotRefusal::BotAlreadyRevoked {
                bot_id: existing.bot_id().clone(),
            });
        }
        SwitchboardBotState::Active => {}
    }
    Ok(existing.into_revoked(revoked_by_person_id, at))
}

/// Start an isolated internal session for an `Active` Switchboard bot (strictly outside `actor_machine_sessions`).
pub fn start_switchboard_bot_internal_session(
    bot: &SwitchboardBotView,
    bot_session_id: BotSessionId,
    at: Timestamp,
) -> Result<BotInternalSessionView, SwitchboardBotRefusal> {
    if bot.state() != SwitchboardBotState::Active {
        return Err(SwitchboardBotRefusal::BotNotActive {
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

/// End an owned `Active` internal session for a Switchboard bot.
pub fn end_switchboard_bot_internal_session(
    bot_id: &SwitchboardBotId,
    existing: &BotInternalSessionView,
    at: Timestamp,
) -> Result<BotInternalSessionView, SwitchboardBotRefusal> {
    if existing.bot_id() != bot_id {
        return Err(SwitchboardBotRefusal::BotSessionNotOwnedByBot {
            bot_id: bot_id.clone(),
            bot_session_id: existing.bot_session_id().clone(),
        });
    }
    if existing.state() == BotInternalSessionState::Ended {
        return Err(SwitchboardBotRefusal::BotSessionAlreadyEnded {
            bot_session_id: existing.bot_session_id().clone(),
        });
    }
    Ok(existing.into_ended(at))
}

/// Build a workspace-anchored Switchboard-bot approval provenance record (`M2`):
/// requires `Active` bot (and owned `Active` internal session when supplied), emitting
/// `origin_kind = ApprovalOriginKind::SwitchboardBot`, `workspace_id = bot.workspace_id()`,
/// and `machine_id = None`.
pub fn build_switchboard_bot_approval_provenance(
    bot: &SwitchboardBotView,
    internal_session: Option<&BotInternalSessionView>,
    approval_request_id: ApprovalRequestId,
    summary: PostText,
    at: Timestamp,
) -> Result<BotApprovalProvenanceView, SwitchboardBotRefusal> {
    if bot.state() != SwitchboardBotState::Active {
        return Err(SwitchboardBotRefusal::BotNotActive {
            bot_id: bot.bot_id().clone(),
            state: bot.state(),
        });
    }
    let bot_session_id = match internal_session {
        None => None,
        Some(session) => {
            if session.bot_id() != bot.bot_id() {
                return Err(SwitchboardBotRefusal::BotSessionNotOwnedByBot {
                    bot_id: bot.bot_id().clone(),
                    bot_session_id: session.bot_session_id().clone(),
                });
            }
            if session.state() != BotInternalSessionState::Active {
                return Err(SwitchboardBotRefusal::BotSessionNotActive {
                    bot_session_id: session.bot_session_id().clone(),
                    state: session.state(),
                });
            }
            Some(session.bot_session_id().clone())
        }
    };
    Ok(BotApprovalProvenanceView::new_switchboard_bot(
        approval_request_id,
        bot.bot_id().clone(),
        bot_session_id,
        bot.workspace_id().clone(),
        summary,
        BotApprovalState::Waiting,
        at,
    ))
}

/// Map a Switchboard bot's live `Active`/`Revoked` state onto the shared checkpoint allowance enum.
#[must_use]
pub const fn bot_state_as_allowance(state: SwitchboardBotState) -> MachineWorkspaceAllowance {
    match state {
        SwitchboardBotState::Active => MachineWorkspaceAllowance::Active,
        SwitchboardBotState::Revoked => MachineWorkspaceAllowance::Withdrawn,
    }
}

/// Shared workspace-access check for a Switchboard bot targeting a workspace `target_workspace_id`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwitchboardBotWorkspaceAccessCheck {
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: SwitchboardBotState,
    pub target_workspace_id: WorkspaceId,
    pub bilateral_state: BilateralCollaborationStatus,
}

/// Admit whether a Switchboard bot may access `target_workspace_id` (home `W` when `Active`,
/// or peer `W2` only while both bot is `Active` and bilateral `W <-> W2` is `Active`).
/// Delegates directly to `admit_direct_send_enqueue`.
#[must_use]
pub fn admit_switchboard_bot_workspace_access(
    check: &SwitchboardBotWorkspaceAccessCheck,
) -> DirectSendEnqueueDecision {
    admit_direct_send_enqueue(&DirectSendEnqueueCheck {
        sender_workspace_id: check.bot_home_workspace_id.clone(),
        sender_allowance: bot_state_as_allowance(check.bot_state),
        recipient_workspace_id: check.target_workspace_id.clone(),
        recipient_allowance: MachineWorkspaceAllowance::Active,
        bilateral_state: check.bilateral_state,
    })
}

/// Checkpoint 1 input for a Switchboard bot participating in direct send enqueue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwitchboardBotDirectSendCheck {
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: SwitchboardBotState,
    pub peer_workspace_id: WorkspaceId,
    pub peer_allowance: MachineWorkspaceAllowance,
    pub bilateral_state: BilateralCollaborationStatus,
}

/// Checkpoint 1 for Switchboard bots — delegates directly to `admit_direct_send_enqueue`.
#[must_use]
pub fn admit_switchboard_bot_direct_send(
    check: &SwitchboardBotDirectSendCheck,
) -> DirectSendEnqueueDecision {
    admit_direct_send_enqueue(&DirectSendEnqueueCheck {
        sender_workspace_id: check.bot_home_workspace_id.clone(),
        sender_allowance: bot_state_as_allowance(check.bot_state),
        recipient_workspace_id: check.peer_workspace_id.clone(),
        recipient_allowance: check.peer_allowance,
        bilateral_state: check.bilateral_state,
    })
}

/// Checkpoint 2 input for a Switchboard bot receiving a workspace notice fanout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwitchboardBotNoticeCheck {
    pub source_workspace_id: WorkspaceId,
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: SwitchboardBotState,
    pub bilateral_state: BilateralCollaborationStatus,
    pub resource: WorkspaceResourceVisibility,
}

/// Checkpoint 2 for Switchboard bots — delegates directly to `admit_workspace_drain_notice`.
#[must_use]
pub fn admit_switchboard_bot_notice_fanout(
    check: &SwitchboardBotNoticeCheck,
) -> WorkspaceDrainNoticeDecision {
    admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
        source_workspace_id: check.source_workspace_id.clone(),
        recipient_workspace_id: check.bot_home_workspace_id.clone(),
        recipient_allowance: bot_state_as_allowance(check.bot_state),
        bilateral_state: check.bilateral_state,
        resource: check.resource.clone(),
    })
}

/// Checkpoint 3 input for delivering an in-flight mail item to a Switchboard bot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwitchboardBotMailDeliveryCheck {
    pub origin_workspace_id: WorkspaceId,
    pub bot_home_workspace_id: WorkspaceId,
    pub bot_state: SwitchboardBotState,
    pub bilateral_state: BilateralCollaborationStatus,
    pub scope: MailDeliveryScope,
}

/// Checkpoint 3 for Switchboard bots — delegates directly to `admit_mail_delivery`.
#[must_use]
pub fn admit_switchboard_bot_mail_delivery(
    check: &SwitchboardBotMailDeliveryCheck,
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
#[path = "switchboard_bot_rules_test.rs"]
mod tests;
