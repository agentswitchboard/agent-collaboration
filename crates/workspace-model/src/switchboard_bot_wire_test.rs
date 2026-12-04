//! Round-trip and cross-field invariant unit tests for `switchboard_bot_wire`.
use super::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalProvenanceViewError,
    BotApprovalProvenanceViewParts, BotApprovalState, BotHarnessSubmission,
    BotInternalSessionState, BotInternalSessionView, BotInternalSessionViewError,
    BotInternalSessionViewParts, SwitchboardBotAnswer, SwitchboardBotCommand,
    SwitchboardBotHarnessKind, SwitchboardBotOperation, SwitchboardBotRefusal,
    SwitchboardBotResult, SwitchboardBotState, SwitchboardBotView, SwitchboardBotViewError,
    SwitchboardBotViewParts,
};
use crate::workspace_collaboration_wire::{CollaborationCaller, CollaborationPageLimit};
use crate::{PostText, ResourceName, Timestamp};
use serde_json::json;
use workspace_ids::{
    ApprovalRequestId, BotSessionId, MachineId, PersonId, RequestId, SwitchboardBotId, WorkspaceId,
};

const WS_A: &str = "019f0000-0000-7000-8000-000000000001";
const WS_B: &str = "019f0000-0000-7000-8000-000000000002";
const BOT_ID: &str = "019f0000-0000-7000-8000-000000000101";
const BOT_SESSION_ID: &str = "019f0000-0000-7000-8000-000000000201";
const APPROVAL_ID: &str = "019f0000-0000-7000-8000-000000000301";
const REQ_ID: &str = "019f0000-0000-7000-8000-000000000401";
const PERSON_ID: &str = "019f0000-0000-7000-8000-000000000501";
const MACHINE_ID: &str = "019f0000-0000-7000-8000-000000000601";
const T0: &str = "2026-12-03T10:00:00Z";
const T1: &str = "2026-12-03T10:05:00Z";

fn ts(raw: &str) -> Timestamp {
    raw.parse().unwrap()
}

fn ws(raw: &str) -> WorkspaceId {
    raw.parse().unwrap()
}

fn bot_id() -> SwitchboardBotId {
    BOT_ID.parse().unwrap()
}

fn session_id() -> BotSessionId {
    BOT_SESSION_ID.parse().unwrap()
}

fn approval_id() -> ApprovalRequestId {
    APPROVAL_ID.parse().unwrap()
}

fn req_id() -> RequestId {
    REQ_ID.parse().unwrap()
}

fn person_id() -> PersonId {
    PERSON_ID.parse().unwrap()
}

fn machine_id() -> MachineId {
    MACHINE_ID.parse().unwrap()
}

fn name(raw: &str) -> ResourceName {
    raw.to_owned().try_into().unwrap()
}

fn text(raw: &str) -> PostText {
    raw.to_owned().try_into().unwrap()
}

#[test]
fn enum_stored_and_wire_roundtrips_are_strict() {
    for kind in [
        SwitchboardBotHarnessKind::PiDurable,
        SwitchboardBotHarnessKind::OssHarness,
    ] {
        assert_eq!(
            SwitchboardBotHarnessKind::from_stored(kind.as_str()),
            Some(kind)
        );
        let wire = serde_json::to_string(&kind).unwrap();
        assert_eq!(
            serde_json::from_str::<SwitchboardBotHarnessKind>(&wire).unwrap(),
            kind
        );
    }
    assert_eq!(
        SwitchboardBotHarnessKind::from_stored("external_webhook"),
        None
    );

    for sub in [
        BotHarnessSubmission::PiDurable,
        BotHarnessSubmission::OssHarness,
        BotHarnessSubmission::ExternalWebhook,
    ] {
        assert_eq!(BotHarnessSubmission::from_wire(sub.as_str()), Some(sub));
        let wire = serde_json::to_string(&sub).unwrap();
        assert_eq!(
            serde_json::from_str::<BotHarnessSubmission>(&wire).unwrap(),
            sub
        );
    }

    for state in [SwitchboardBotState::Active, SwitchboardBotState::Revoked] {
        assert_eq!(
            SwitchboardBotState::from_stored(state.as_str()),
            Some(state)
        );
        let wire = serde_json::to_string(&state).unwrap();
        assert_eq!(
            serde_json::from_str::<SwitchboardBotState>(&wire).unwrap(),
            state
        );
    }

    for state in [
        BotInternalSessionState::Active,
        BotInternalSessionState::Ended,
    ] {
        assert_eq!(
            BotInternalSessionState::from_stored(state.as_str()),
            Some(state)
        );
        let wire = serde_json::to_string(&state).unwrap();
        assert_eq!(
            serde_json::from_str::<BotInternalSessionState>(&wire).unwrap(),
            state
        );
    }

    for origin in [
        ApprovalOriginKind::SwitchboardBot,
        ApprovalOriginKind::MachineSession,
    ] {
        assert_eq!(
            ApprovalOriginKind::from_stored(origin.as_str()),
            Some(origin)
        );
        let wire = serde_json::to_string(&origin).unwrap();
        assert_eq!(
            serde_json::from_str::<ApprovalOriginKind>(&wire).unwrap(),
            origin
        );
    }

    assert_eq!(
        BotApprovalState::from_stored("waiting"),
        Some(BotApprovalState::Waiting)
    );
    assert_eq!(BotApprovalState::from_stored("decided"), None);
}

#[test]
fn bot_view_enforces_revocation_invariants() {
    let active = SwitchboardBotView::try_from(SwitchboardBotViewParts {
        bot_id: bot_id(),
        workspace_id: ws(WS_A),
        display_name: name("Deploy Bot"),
        harness_kind: SwitchboardBotHarnessKind::PiDurable,
        state: SwitchboardBotState::Active,
        registered_by_person_id: person_id(),
        revoked_by_person_id: None,
        revoked_at: None,
        created_at: ts(T0),
        updated_at: ts(T0),
    })
    .unwrap();
    let encoded = serde_json::to_value(&active).unwrap();
    assert_eq!(
        serde_json::from_value::<SwitchboardBotView>(encoded).unwrap(),
        active
    );

    assert_eq!(
        SwitchboardBotView::try_from(SwitchboardBotViewParts {
            bot_id: bot_id(),
            workspace_id: ws(WS_A),
            display_name: name("Deploy Bot"),
            harness_kind: SwitchboardBotHarnessKind::PiDurable,
            state: SwitchboardBotState::Active,
            registered_by_person_id: person_id(),
            revoked_by_person_id: Some(person_id()),
            revoked_at: Some(ts(T1)),
            created_at: ts(T0),
            updated_at: ts(T1),
        }),
        Err(SwitchboardBotViewError::ActiveCannotHaveRevocation)
    );
    assert_eq!(
        SwitchboardBotView::try_from(SwitchboardBotViewParts {
            bot_id: bot_id(),
            workspace_id: ws(WS_A),
            display_name: name("Deploy Bot"),
            harness_kind: SwitchboardBotHarnessKind::OssHarness,
            state: SwitchboardBotState::Revoked,
            registered_by_person_id: person_id(),
            revoked_by_person_id: None,
            revoked_at: None,
            created_at: ts(T0),
            updated_at: ts(T1),
        }),
        Err(SwitchboardBotViewError::RevokedRequiresRevocation)
    );
    assert_eq!(
        SwitchboardBotView::try_from(SwitchboardBotViewParts {
            bot_id: bot_id(),
            workspace_id: ws(WS_A),
            display_name: name("Deploy Bot"),
            harness_kind: SwitchboardBotHarnessKind::OssHarness,
            state: SwitchboardBotState::Revoked,
            registered_by_person_id: person_id(),
            revoked_by_person_id: Some(person_id()),
            revoked_at: None,
            created_at: ts(T0),
            updated_at: ts(T1),
        }),
        Err(SwitchboardBotViewError::IncompleteRevocationMetadata)
    );
}

#[test]
fn bot_internal_session_and_approval_views_enforce_invariants() {
    assert_eq!(
        BotInternalSessionView::try_from(BotInternalSessionViewParts {
            bot_session_id: session_id(),
            bot_id: bot_id(),
            workspace_id: ws(WS_A),
            state: BotInternalSessionState::Active,
            started_at: ts(T0),
            ended_at: Some(ts(T1)),
            created_at: ts(T0),
            updated_at: ts(T1),
        }),
        Err(BotInternalSessionViewError::ActiveCannotHaveEndedAt)
    );
    assert_eq!(
        BotInternalSessionView::try_from(BotInternalSessionViewParts {
            bot_session_id: session_id(),
            bot_id: bot_id(),
            workspace_id: ws(WS_A),
            state: BotInternalSessionState::Ended,
            started_at: ts(T0),
            ended_at: None,
            created_at: ts(T0),
            updated_at: ts(T1),
        }),
        Err(BotInternalSessionViewError::EndedRequiresEndedAt)
    );

    assert_eq!(
        BotApprovalProvenanceView::try_from(BotApprovalProvenanceViewParts {
            approval_request_id: approval_id(),
            bot_id: bot_id(),
            bot_session_id: Some(session_id()),
            origin_kind: ApprovalOriginKind::MachineSession,
            workspace_id: ws(WS_A),
            machine_id: None,
            summary: text("Approve bot action"),
            state: BotApprovalState::Waiting,
            created_at: ts(T0),
            updated_at: ts(T0),
        }),
        Err(BotApprovalProvenanceViewError::OriginKindMustBeSwitchboardBot)
    );
    assert_eq!(
        BotApprovalProvenanceView::try_from(BotApprovalProvenanceViewParts {
            approval_request_id: approval_id(),
            bot_id: bot_id(),
            bot_session_id: None,
            origin_kind: ApprovalOriginKind::SwitchboardBot,
            workspace_id: ws(WS_A),
            machine_id: Some(machine_id()),
            summary: text("Approve bot action"),
            state: BotApprovalState::Waiting,
            created_at: ts(T0),
            updated_at: ts(T0),
        }),
        Err(BotApprovalProvenanceViewError::MachineIdMustBeNull)
    );
}

#[test]
fn operations_and_results_roundtrip_all_variants() {
    let operations = vec![
        SwitchboardBotOperation::RegisterBot {
            request_id: req_id(),
            home_workspaces: vec![ws(WS_A), ws(WS_B)],
            display_name: name("Triage Bot"),
            harness_kind: BotHarnessSubmission::ExternalWebhook,
        },
        SwitchboardBotOperation::RevokeBot {
            request_id: req_id(),
            bot_id: bot_id(),
        },
        SwitchboardBotOperation::GetBot { bot_id: bot_id() },
        SwitchboardBotOperation::ListBots {
            workspace_id: Some(ws(WS_A)),
            state: Some(SwitchboardBotState::Active),
            limit: CollaborationPageLimit::new(20).unwrap(),
            after_bot_id: Some(bot_id()),
        },
        SwitchboardBotOperation::StartInternalSession {
            request_id: req_id(),
            bot_id: bot_id(),
        },
        SwitchboardBotOperation::EndInternalSession {
            request_id: req_id(),
            bot_id: bot_id(),
            bot_session_id: session_id(),
        },
        SwitchboardBotOperation::ListInternalSessions {
            bot_id: bot_id(),
            limit: CollaborationPageLimit::default(),
            after_bot_session_id: None,
        },
        SwitchboardBotOperation::RaiseBotApproval {
            request_id: req_id(),
            bot_id: bot_id(),
            bot_session_id: Some(session_id()),
            summary: text("Need owner approval"),
        },
        SwitchboardBotOperation::ListBotApprovals {
            bot_id: Some(bot_id()),
            workspace_id: Some(ws(WS_A)),
            limit: CollaborationPageLimit::default(),
            after_approval_request_id: Some(approval_id()),
        },
    ];
    for operation in operations {
        let cmd = SwitchboardBotCommand {
            caller: CollaborationCaller::Person {
                person_id: person_id(),
            },
            operation,
        };
        let encoded = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            serde_json::from_value::<SwitchboardBotCommand>(encoded).unwrap(),
            cmd
        );
    }

    let result = SwitchboardBotResult::Done {
        answer: SwitchboardBotAnswer::ApprovalsListed {
            limit: CollaborationPageLimit::default(),
            after_approval_request_id: None,
            approvals: vec![
                BotApprovalProvenanceView::try_from(BotApprovalProvenanceViewParts {
                    approval_request_id: approval_id(),
                    bot_id: bot_id(),
                    bot_session_id: Some(session_id()),
                    origin_kind: ApprovalOriginKind::SwitchboardBot,
                    workspace_id: ws(WS_A),
                    machine_id: None,
                    summary: text("Need owner approval"),
                    state: BotApprovalState::Waiting,
                    created_at: ts(T0),
                    updated_at: ts(T0),
                })
                .unwrap(),
            ],
            next_after_approval_request_id: None,
        },
    };
    let encoded = serde_json::to_value(&result).unwrap();
    assert_eq!(
        serde_json::from_value::<SwitchboardBotResult>(encoded).unwrap(),
        result
    );

    let refusal = SwitchboardBotResult::Refused {
        refusal: SwitchboardBotRefusal::MultipleHomeWorkspacesNotAllowed { count: 2 },
    };
    let encoded_refusal = serde_json::to_value(&refusal).unwrap();
    assert_eq!(
        encoded_refusal,
        json!({
            "kind": "refused",
            "refusal": {
                "kind": "multipleHomeWorkspacesNotAllowed",
                "count": 2
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<SwitchboardBotResult>(encoded_refusal).unwrap(),
        refusal
    );
}
