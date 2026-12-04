//! Unit tests for pure Switchboard bot rules (`R3`, `M2`, `D2`).
use super::{
    SwitchboardBotDirectSendCheck, SwitchboardBotMailDeliveryCheck, SwitchboardBotNoticeCheck,
    SwitchboardBotWorkspaceAccessCheck, ValidatedBotRegistration,
    admit_switchboard_bot_direct_send, admit_switchboard_bot_mail_delivery,
    admit_switchboard_bot_notice_fanout, admit_switchboard_bot_workspace_access,
    apply_switchboard_bot_revocation, build_registered_switchboard_bot,
    build_switchboard_bot_approval_provenance, end_switchboard_bot_internal_session,
    start_switchboard_bot_internal_session, validate_switchboard_bot_registration,
};
use crate::fixtures::id;
use crate::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueDecision, DirectSendEnqueueRefusal,
    MachineWorkspaceAllowance, MailDeliveryBlock, MailDeliveryDecision, MailDeliveryScope,
    WorkspaceDrainNoticeDecision, WorkspaceDrainNoticeSkip, WorkspaceResourceVisibility,
};
use workspace_model::switchboard_bot_wire::{
    ApprovalOriginKind, BotApprovalState, BotHarnessSubmission, BotInternalSessionState,
    SwitchboardBotHarnessKind, SwitchboardBotRefusal, SwitchboardBotState,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationState,
};
use workspace_model::{
    ApprovalRequestId, BotSessionId, PersonId, PostText, ResourceName, SwitchboardBotId, ThreadId,
    Timestamp, WorkspaceId,
};

fn person(n: u32) -> CollaborationCaller {
    CollaborationCaller::Person { person_id: id(n) }
}

fn session_caller() -> CollaborationCaller {
    CollaborationCaller::Session {
        session: SessionRef {
            machine_id: id(900),
            session_id: "codex/unit".parse().unwrap(),
        },
    }
}

fn ws(n: u32) -> WorkspaceId {
    id(n)
}

fn ts(raw: &str) -> Timestamp {
    raw.parse().unwrap()
}

fn name(raw: &str) -> ResourceName {
    raw.to_owned().try_into().unwrap()
}

fn summary(raw: &str) -> PostText {
    raw.to_owned().try_into().unwrap()
}

#[test]
fn registration_enforces_person_internal_harness_and_single_home_workspace() {
    assert_eq!(
        validate_switchboard_bot_registration(
            &session_caller(),
            &[ws(1)],
            BotHarnessSubmission::PiDurable
        ),
        Err(SwitchboardBotRefusal::PersonCallerRequired {})
    );
    assert_eq!(
        validate_switchboard_bot_registration(
            &person(10),
            &[ws(1)],
            BotHarnessSubmission::ExternalWebhook
        ),
        Err(SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {})
    );
    assert_eq!(
        validate_switchboard_bot_registration(&person(10), &[], BotHarnessSubmission::PiDurable),
        Err(SwitchboardBotRefusal::HomeWorkspaceRequired {})
    );
    assert_eq!(
        validate_switchboard_bot_registration(
            &person(10),
            &[ws(1), ws(2)],
            BotHarnessSubmission::OssHarness
        ),
        Err(SwitchboardBotRefusal::MultipleHomeWorkspacesNotAllowed { count: 2 })
    );

    let ok = validate_switchboard_bot_registration(
        &person(10),
        &[ws(1)],
        BotHarnessSubmission::PiDurable,
    )
    .unwrap();
    assert_eq!(
        ok,
        ValidatedBotRegistration {
            registered_by_person_id: id::<PersonId>(10),
            home_workspace_id: ws(1),
            harness_kind: SwitchboardBotHarnessKind::PiDurable,
        }
    );
}

#[test]
fn bot_lifecycle_internal_sessions_and_approval_provenance_rules() {
    let reg = validate_switchboard_bot_registration(
        &person(10),
        &[ws(1)],
        BotHarnessSubmission::OssHarness,
    )
    .unwrap();
    let bot_id: SwitchboardBotId = id(20);
    let bot = build_registered_switchboard_bot(
        bot_id.clone(),
        &reg,
        name("Ops Bot"),
        ts("2026-12-03T10:00:00Z"),
    );
    let session = start_switchboard_bot_internal_session(
        &bot,
        id::<BotSessionId>(30),
        ts("2026-12-03T10:01:00Z"),
    )
    .unwrap();
    assert_eq!(session.state(), BotInternalSessionState::Active);

    let approval = build_switchboard_bot_approval_provenance(
        &bot,
        Some(&session),
        id::<ApprovalRequestId>(40),
        summary("Deploy release"),
        ts("2026-12-03T10:02:00Z"),
    )
    .unwrap();
    assert_eq!(approval.origin_kind(), ApprovalOriginKind::SwitchboardBot);
    assert_eq!(approval.workspace_id(), &ws(1));
    assert_eq!(approval.machine_id(), None);
    assert_eq!(approval.state(), BotApprovalState::Waiting);

    // Foreign bot cannot end or attach another bot's internal session.
    let other_bot_id: SwitchboardBotId = id(21);
    assert_eq!(
        end_switchboard_bot_internal_session(&other_bot_id, &session, ts("2026-12-03T10:03:00Z")),
        Err(SwitchboardBotRefusal::BotSessionNotOwnedByBot {
            bot_id: other_bot_id,
            bot_session_id: session.bot_session_id().clone(),
        })
    );

    let ended = end_switchboard_bot_internal_session(&bot_id, &session, ts("2026-12-03T10:03:00Z"))
        .unwrap();
    assert_eq!(ended.state(), BotInternalSessionState::Ended);
    assert_eq!(
        build_switchboard_bot_approval_provenance(
            &bot,
            Some(&ended),
            id::<ApprovalRequestId>(41),
            summary("After end"),
            ts("2026-12-03T10:04:00Z"),
        ),
        Err(SwitchboardBotRefusal::BotSessionNotActive {
            bot_session_id: ended.bot_session_id().clone(),
            state: BotInternalSessionState::Ended,
        })
    );

    let revoked =
        apply_switchboard_bot_revocation(&person(11), &bot, ts("2026-12-03T10:05:00Z")).unwrap();
    assert_eq!(revoked.state(), SwitchboardBotState::Revoked);
    assert_eq!(
        apply_switchboard_bot_revocation(&person(11), &revoked, ts("2026-12-03T10:06:00Z")),
        Err(SwitchboardBotRefusal::BotAlreadyRevoked {
            bot_id: bot_id.clone(),
        })
    );
    assert_eq!(
        build_switchboard_bot_approval_provenance(
            &revoked,
            None,
            id::<ApprovalRequestId>(42),
            summary("While revoked"),
            ts("2026-12-03T10:06:00Z"),
        ),
        Err(SwitchboardBotRefusal::BotNotActive {
            bot_id,
            state: SwitchboardBotState::Revoked,
        })
    );
}

#[test]
fn bot_boundary_predicates_delegate_to_three_checkpoints() {
    let tid: ThreadId = id(50);
    // Home workspace W succeeds while Active, fails when Revoked.
    assert_eq!(
        admit_switchboard_bot_workspace_access(&SwitchboardBotWorkspaceAccessCheck {
            bot_home_workspace_id: ws(1),
            bot_state: SwitchboardBotState::Active,
            target_workspace_id: ws(1),
            bilateral_state: BilateralCollaborationStatus::Absent,
        }),
        DirectSendEnqueueDecision::Admitted
    );
    assert_eq!(
        admit_switchboard_bot_workspace_access(&SwitchboardBotWorkspaceAccessCheck {
            bot_home_workspace_id: ws(1),
            bot_state: SwitchboardBotState::Revoked,
            target_workspace_id: ws(1),
            bilateral_state: BilateralCollaborationStatus::Absent,
        }),
        DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::SenderWorkspaceAllowanceWithdrawn
        )
    );

    // Cross-workspace W <-> W2 requires Active bilateral AND Active bot.
    assert_eq!(
        admit_switchboard_bot_direct_send(&SwitchboardBotDirectSendCheck {
            bot_home_workspace_id: ws(1),
            bot_state: SwitchboardBotState::Active,
            peer_workspace_id: ws(2),
            peer_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: BilateralCollaborationStatus::State(
                WorkspaceCollaborationState::Proposed
            ),
        }),
        DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                state: BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed),
            }
        )
    );
    assert_eq!(
        admit_switchboard_bot_notice_fanout(&SwitchboardBotNoticeCheck {
            source_workspace_id: ws(2),
            bot_home_workspace_id: ws(1),
            bot_state: SwitchboardBotState::Active,
            bilateral_state: BilateralCollaborationStatus::State(
                WorkspaceCollaborationState::Active
            ),
            resource: WorkspaceResourceVisibility::InternalProject,
        }),
        WorkspaceDrainNoticeDecision::Skip(WorkspaceDrainNoticeSkip::InternalProjectPrivate)
    );
    assert_eq!(
        admit_switchboard_bot_mail_delivery(&SwitchboardBotMailDeliveryCheck {
            origin_workspace_id: ws(2),
            bot_home_workspace_id: ws(1),
            bot_state: SwitchboardBotState::Revoked,
            bilateral_state: BilateralCollaborationStatus::State(
                WorkspaceCollaborationState::Active
            ),
            scope: MailDeliveryScope::SharedThreadNotice {
                thread_id: tid,
                invitation_still_active: true,
            },
        }),
        MailDeliveryDecision::Block(MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn)
    );
}
