//! Exhaustive unit tests for the three-checkpoint admission predicates and shared-thread invitation rules.
use super::{
    BilateralCollaborationStatus, DirectSendEnqueueCheck, DirectSendEnqueueDecision,
    DirectSendEnqueueRefusal, MachineWorkspaceAllowance, MailDeliveryBlock, MailDeliveryCheck,
    MailDeliveryDecision, MailDeliveryScope, SharedThreadInvitationCheck,
    SharedThreadInvitationDecision, WorkspaceDrainNoticeCheck, WorkspaceDrainNoticeDecision,
    WorkspaceDrainNoticeSkip, WorkspaceResourceVisibility, admit_direct_send_enqueue,
    admit_mail_delivery, admit_shared_thread_invitation, admit_workspace_drain_notice,
};
use crate::fixtures::id;
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, SessionRef, WorkspaceCollaborationRefusal, WorkspaceCollaborationState,
};
use workspace_model::{PersonId, ThreadId, WorkspaceId};

const ALL_BILATERAL: [BilateralCollaborationStatus; 4] = [
    BilateralCollaborationStatus::Absent,
    BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed),
    BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active),
    BilateralCollaborationStatus::State(WorkspaceCollaborationState::Revoked),
];

#[test]
fn checkpoint_1_direct_send_enqueue_checks_allowances_and_bilateral_independently() {
    let ws_a: WorkspaceId = id(1);
    let ws_b: WorkspaceId = id(2);

    // Same workspace admitted regardless of bilateral status, provided both allowances are active.
    for status in ALL_BILATERAL {
        assert_eq!(
            admit_direct_send_enqueue(&DirectSendEnqueueCheck {
                sender_workspace_id: ws_a.clone(),
                sender_allowance: MachineWorkspaceAllowance::Active,
                recipient_workspace_id: ws_a.clone(),
                recipient_allowance: MachineWorkspaceAllowance::Active,
                bilateral_state: status,
            }),
            DirectSendEnqueueDecision::Admitted
        );
    }

    // Cross-workspace admitted ONLY when both allowances AND bilateral collaboration are active.
    for (status, expected) in [
        (
            BilateralCollaborationStatus::Absent,
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                    state: BilateralCollaborationStatus::Absent,
                },
            ),
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed),
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                    state: BilateralCollaborationStatus::State(
                        WorkspaceCollaborationState::Proposed,
                    ),
                },
            ),
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active),
            DirectSendEnqueueDecision::Admitted,
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Revoked),
            DirectSendEnqueueDecision::Refused(
                DirectSendEnqueueRefusal::BilateralCollaborationInactive {
                    state: BilateralCollaborationStatus::State(
                        WorkspaceCollaborationState::Revoked,
                    ),
                },
            ),
        ),
    ] {
        let decision = admit_direct_send_enqueue(&DirectSendEnqueueCheck {
            sender_workspace_id: ws_a.clone(),
            sender_allowance: MachineWorkspaceAllowance::Active,
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: status,
        });
        assert_eq!(decision, expected);
    }

    // Withdrawing sender or recipient allowance refuses EVEN while bilateral collaboration is Active.
    assert_eq!(
        admit_direct_send_enqueue(&DirectSendEnqueueCheck {
            sender_workspace_id: ws_a.clone(),
            sender_allowance: MachineWorkspaceAllowance::Withdrawn,
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: BilateralCollaborationStatus::State(
                WorkspaceCollaborationState::Active
            ),
        }),
        DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::SenderWorkspaceAllowanceWithdrawn
        )
    );
    assert_eq!(
        admit_direct_send_enqueue(&DirectSendEnqueueCheck {
            sender_workspace_id: ws_a,
            sender_allowance: MachineWorkspaceAllowance::Active,
            recipient_workspace_id: ws_b,
            recipient_allowance: MachineWorkspaceAllowance::Withdrawn,
            bilateral_state: BilateralCollaborationStatus::State(
                WorkspaceCollaborationState::Active
            ),
        }),
        DirectSendEnqueueDecision::Refused(
            DirectSendEnqueueRefusal::RecipientWorkspaceAllowanceWithdrawn
        )
    );
}

#[test]
fn checkpoint_2_workspace_drain_enforces_private_by_default_and_dual_predicates() {
    let ws_a: WorkspaceId = id(1);
    let ws_b: WorkspaceId = id(2);
    let thread_id: ThreadId = id(30);
    let active = BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active);

    // Same workspace internal resources fan out when recipient allowance is Active.
    for resource in [
        WorkspaceResourceVisibility::InternalProject,
        WorkspaceResourceVisibility::InternalWorkLog,
        WorkspaceResourceVisibility::Thread {
            thread_id: thread_id.clone(),
            invited_to_recipient_workspace: false,
        },
    ] {
        assert_eq!(
            admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
                source_workspace_id: ws_a.clone(),
                recipient_workspace_id: ws_a.clone(),
                recipient_allowance: MachineWorkspaceAllowance::Active,
                bilateral_state: BilateralCollaborationStatus::Absent,
                resource,
            }),
            WorkspaceDrainNoticeDecision::Fanout
        );
    }

    // Cross-workspace internal projects, work logs, and uninvited threads are ALWAYS private even while Active.
    assert_eq!(
        admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
            source_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: active,
            resource: WorkspaceResourceVisibility::InternalProject,
        }),
        WorkspaceDrainNoticeDecision::Skip(WorkspaceDrainNoticeSkip::InternalProjectPrivate)
    );
    assert_eq!(
        admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
            source_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: active,
            resource: WorkspaceResourceVisibility::InternalWorkLog,
        }),
        WorkspaceDrainNoticeDecision::Skip(WorkspaceDrainNoticeSkip::InternalWorkLogPrivate)
    );
    assert_eq!(
        admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
            source_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: active,
            resource: WorkspaceResourceVisibility::Thread {
                thread_id: thread_id.clone(),
                invited_to_recipient_workspace: false,
            },
        }),
        WorkspaceDrainNoticeDecision::Skip(WorkspaceDrainNoticeSkip::ThreadNotInvitedToWorkspace {
            thread_id: thread_id.clone(),
        })
    );

    // Invited thread across workspaces requires BOTH active allowance AND active bilateral collaboration.
    for (status, expected) in [
        (
            BilateralCollaborationStatus::Absent,
            WorkspaceDrainNoticeDecision::Skip(
                WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                    state: BilateralCollaborationStatus::Absent,
                },
            ),
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed),
            WorkspaceDrainNoticeDecision::Skip(
                WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                    state: BilateralCollaborationStatus::State(
                        WorkspaceCollaborationState::Proposed,
                    ),
                },
            ),
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active),
            WorkspaceDrainNoticeDecision::Fanout,
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Revoked),
            WorkspaceDrainNoticeDecision::Skip(
                WorkspaceDrainNoticeSkip::BilateralCollaborationInactive {
                    state: BilateralCollaborationStatus::State(
                        WorkspaceCollaborationState::Revoked,
                    ),
                },
            ),
        ),
    ] {
        let decision = admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
            source_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: status,
            resource: WorkspaceResourceVisibility::Thread {
                thread_id: thread_id.clone(),
                invited_to_recipient_workspace: true,
            },
        });
        assert_eq!(decision, expected);
    }

    assert_eq!(
        admit_workspace_drain_notice(&WorkspaceDrainNoticeCheck {
            source_workspace_id: ws_a,
            recipient_workspace_id: ws_b,
            recipient_allowance: MachineWorkspaceAllowance::Withdrawn,
            bilateral_state: active,
            resource: WorkspaceResourceVisibility::Thread {
                thread_id,
                invited_to_recipient_workspace: true,
            },
        }),
        WorkspaceDrainNoticeDecision::Skip(
            WorkspaceDrainNoticeSkip::RecipientWorkspaceAllowanceWithdrawn
        )
    );
}

#[test]
fn checkpoint_3_mail_delivery_rechecks_allowance_bilateral_and_thread_invitation() {
    let ws_a: WorkspaceId = id(1);
    let ws_b: WorkspaceId = id(2);
    let thread_id: ThreadId = id(30);
    let active = BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active);

    // Same workspace delivers when allowance active, blocks when withdrawn.
    assert_eq!(
        admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_a.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: BilateralCollaborationStatus::Absent,
            scope: MailDeliveryScope::DirectMessage,
        }),
        MailDeliveryDecision::Deliver
    );
    assert_eq!(
        admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_a.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Withdrawn,
            bilateral_state: active,
            scope: MailDeliveryScope::DirectMessage,
        }),
        MailDeliveryDecision::Block(MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn)
    );

    // Cross-workspace DM and shared thread notice both block when recipient allowance is withdrawn,
    // even while bilateral collaboration and the shared-thread invitation remain active.
    assert_eq!(
        admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Withdrawn,
            bilateral_state: active,
            scope: MailDeliveryScope::DirectMessage,
        }),
        MailDeliveryDecision::Block(MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn)
    );
    assert_eq!(
        admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Withdrawn,
            bilateral_state: active,
            scope: MailDeliveryScope::SharedThreadNotice {
                thread_id: thread_id.clone(),
                invitation_still_active: true,
            },
        }),
        MailDeliveryDecision::Block(MailDeliveryBlock::RecipientWorkspaceAllowanceWithdrawn)
    );

    // Cross-workspace DM & shared thread notice respect every predicate independently.
    for (status, expected) in [
        (
            BilateralCollaborationStatus::Absent,
            MailDeliveryDecision::Block(MailDeliveryBlock::BilateralCollaborationInactive {
                state: BilateralCollaborationStatus::Absent,
            }),
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed),
            MailDeliveryDecision::Block(MailDeliveryBlock::BilateralCollaborationInactive {
                state: BilateralCollaborationStatus::State(WorkspaceCollaborationState::Proposed),
            }),
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active),
            MailDeliveryDecision::Deliver,
        ),
        (
            BilateralCollaborationStatus::State(WorkspaceCollaborationState::Revoked),
            MailDeliveryDecision::Block(MailDeliveryBlock::BilateralCollaborationInactive {
                state: BilateralCollaborationStatus::State(WorkspaceCollaborationState::Revoked),
            }),
        ),
    ] {
        let dm = admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: status,
            scope: MailDeliveryScope::DirectMessage,
        });
        assert_eq!(dm, expected);
    }

    assert_eq!(
        admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a.clone(),
            recipient_workspace_id: ws_b.clone(),
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: active,
            scope: MailDeliveryScope::SharedThreadNotice {
                thread_id: thread_id.clone(),
                invitation_still_active: true,
            },
        }),
        MailDeliveryDecision::Deliver
    );
    assert_eq!(
        admit_mail_delivery(&MailDeliveryCheck {
            origin_workspace_id: ws_a,
            recipient_workspace_id: ws_b,
            recipient_allowance: MachineWorkspaceAllowance::Active,
            bilateral_state: active,
            scope: MailDeliveryScope::SharedThreadNotice {
                thread_id: thread_id.clone(),
                invitation_still_active: false,
            },
        }),
        MailDeliveryDecision::Block(MailDeliveryBlock::SharedThreadInvitationRevoked { thread_id })
    );
}

#[test]
fn shared_thread_invitation_checks_every_precondition_in_order() {
    let ws_a: WorkspaceId = id(1);
    let ws_b: WorkspaceId = id(2);
    let ws_c: WorkspaceId = id(3);
    let thread_id: ThreadId = id(30);
    let person_id: PersonId = id(40);
    let person = CollaborationCaller::Person {
        person_id: person_id.clone(),
    };
    let session = CollaborationCaller::Session {
        session: SessionRef {
            machine_id: id(90),
            session_id: "codex/session-1".parse().unwrap(),
        },
    };
    let active = BilateralCollaborationStatus::State(WorkspaceCollaborationState::Active);

    assert_eq!(
        admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller: session,
            host_workspace_id: ws_a.clone(),
            thread_workspace_id: ws_a.clone(),
            thread_id: thread_id.clone(),
            invited_workspace_id: ws_b.clone(),
            bilateral_state: active,
            already_invited: false,
        }),
        SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::PersonCallerRequired {}
        )
    );

    assert_eq!(
        admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller: person.clone(),
            host_workspace_id: ws_a.clone(),
            thread_workspace_id: ws_a.clone(),
            thread_id: thread_id.clone(),
            invited_workspace_id: ws_a.clone(),
            bilateral_state: active,
            already_invited: false,
        }),
        SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                workspace_id: ws_a.clone(),
            }
        )
    );

    assert_eq!(
        admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller: person.clone(),
            host_workspace_id: ws_a.clone(),
            thread_workspace_id: ws_c,
            thread_id: thread_id.clone(),
            invited_workspace_id: ws_b.clone(),
            bilateral_state: active,
            already_invited: false,
        }),
        SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::ThreadNotInHostWorkspace {
                host_workspace_id: ws_a.clone(),
                thread_id: thread_id.clone(),
            }
        )
    );

    assert_eq!(
        admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller: person.clone(),
            host_workspace_id: ws_b.clone(),
            thread_workspace_id: ws_b.clone(),
            thread_id: thread_id.clone(),
            invited_workspace_id: ws_a.clone(),
            bilateral_state: BilateralCollaborationStatus::State(
                WorkspaceCollaborationState::Proposed
            ),
            already_invited: false,
        }),
        SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::CollaborationNotActive {
                workspace_a_id: ws_a.clone(),
                workspace_b_id: ws_b.clone(),
                state: Some(WorkspaceCollaborationState::Proposed),
            }
        )
    );

    assert_eq!(
        admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller: person.clone(),
            host_workspace_id: ws_a.clone(),
            thread_workspace_id: ws_a.clone(),
            thread_id: thread_id.clone(),
            invited_workspace_id: ws_b.clone(),
            bilateral_state: active,
            already_invited: true,
        }),
        SharedThreadInvitationDecision::Refused(
            WorkspaceCollaborationRefusal::SharedThreadAlreadyInvited {
                thread_id: thread_id.clone(),
                invited_workspace_id: ws_b.clone(),
            }
        )
    );

    assert_eq!(
        admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller: person,
            host_workspace_id: ws_a.clone(),
            thread_workspace_id: ws_a,
            thread_id,
            invited_workspace_id: ws_b,
            bilateral_state: active,
            already_invited: false,
        }),
        SharedThreadInvitationDecision::Admitted {
            invited_by_person_id: person_id,
        }
    );
}
