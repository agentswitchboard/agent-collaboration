use crate::{FrameDirection, ProtocolError, decode_text};
use serde_json::{Value, json};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000d201";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d202";
const CORRELATION: &str = "019f0000-0000-7000-8000-00000000d203";

#[test]
fn workspace_lookup_codec_rejects_positional_body_decoder() {
    assert_named_body(
        "lookupOrganizationWorkspace",
        json!({"workspaceId":WORKSPACE}),
        json!([WORKSPACE]),
    );
}

#[test]
fn change_records_codec_rejects_positional_body_decoder() {
    assert_named_body(
        "readOrganizationChangeRecords",
        json!({"after":null,"limit":1}),
        json!([null, 1]),
    );
}

fn assert_named_body(call: &str, named: Value, positional: Value) {
    let frame = |body: Value| {
        json!({
            "kind":"callCentral", "correlationId":CORRELATION,
            "request":{"call":call,"envelope":{"target":ORGANIZATION,"body":body}},
        })
        .to_string()
    };
    assert!(decode_text(&frame(named), FrameDirection::ToCentral).is_ok());
    let decoded = decode_text(&frame(positional), FrameDirection::ToCentral);
    assert!(
        matches!(decoded, Err(ProtocolError::Json(_))),
        "{call}: positional body must be rejected as invalid JSON, got {decoded:?}",
    );
}

#[test]
fn machine_revocation_codec_rejects_positional_body_decoder() {
    assert_named_body(
        "revokeOrganizationMachineEnrollment",
        json!({"operationId":CORRELATION,"enrollmentId":WORKSPACE}),
        json!([CORRELATION, WORKSPACE]),
    );
}

#[test]
fn machine_revocation_wire_names_each_answer_and_refuses_unknown_fields() {
    use super::{
        RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentRefusal as Refusal,
        RevokeOrganizationMachineEnrollmentResult as Answer,
    };
    let within_seconds = std::num::NonZeroU32::new(900).unwrap();
    for (answer, wire) in [
        (Answer::Revoked {}, json!({"result":"revoked"})),
        (Answer::NotFound {}, json!({"result":"notFound"})),
        (Answer::AlreadyEnded {}, json!({"result":"alreadyEnded"})),
        (
            Answer::Refused {
                reason: Refusal::NotPermitted {},
            },
            json!({"result":"refused","reason":{"kind":"notPermitted"}}),
        ),
        (
            Answer::Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            },
            json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":900}}),
        ),
    ] {
        assert_eq!(serde_json::to_value(answer).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Answer>(wire).unwrap(), answer);
    }
    let extra = json!({"operationId":CORRELATION,"enrollmentId":WORKSPACE,"actor":ORGANIZATION});
    assert!(serde_json::from_value::<RevokeOrganizationMachineEnrollment>(extra).is_err());
}

#[test]
fn workspace_collaboration_codec_round_trips_and_rejects_positional_body() {
    use crate::{
        CentralCallReply, CentralLinkRpc, DataFrame, LinkFrame, TypedCallResult, encode_text,
    };
    use fleet_rpc::Envelope;
    use workspace_model::workspace_collaboration_wire::{
        CanonicalWorkspacePair, CollaborationSide, CollaborationViewSeed,
        WorkspaceCollaborationAnswer, WorkspaceCollaborationResult, WorkspaceCollaborationView,
    };

    assert_named_body(
        "workspaceCollaboration",
        json!({
            "kind": "propose",
            "requestId": CORRELATION,
            "proposingWorkspaceId": ORGANIZATION,
            "peerWorkspaceId": WORKSPACE
        }),
        json!(["propose", CORRELATION, ORGANIZATION, WORKSPACE]),
    );

    let pair =
        CanonicalWorkspacePair::new(ORGANIZATION.parse().unwrap(), WORKSPACE.parse().unwrap())
            .unwrap();
    let ts: workspace_model::Timestamp = "2026-12-03T10:00:00Z".parse().unwrap();
    let view = WorkspaceCollaborationView::proposed(CollaborationViewSeed {
        collaboration_id: CORRELATION.parse().unwrap(),
        pair,
        proposed_by_side: CollaborationSide::SideA,
        proposed_by_person_id: ORGANIZATION.parse().unwrap(),
        created_at: ts,
        updated_at: ts,
    });
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: CORRELATION.parse().unwrap(),
        result: Box::new(TypedCallResult::Answered {
            reply: super::WorkspaceCollaborationRpc::reply(Envelope {
                target: ORGANIZATION.to_owned().try_into().unwrap(),
                body: Box::new(WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::Proposed {
                        request_id: CORRELATION.parse().unwrap(),
                        collaboration: Box::new(view),
                    },
                }),
            }),
        }),
    });
    let encoded = encode_text(&frame, FrameDirection::ToRouter).unwrap();
    let decoded = decode_text(&encoded, FrameDirection::ToRouter).unwrap();
    assert_eq!(decoded, frame);
    let LinkFrame::Data(DataFrame::CentralCallReply { result, .. }) = decoded else {
        panic!("expected reply");
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::WorkspaceCollaboration(_),
    } = *result
    else {
        panic!("expected workspace collaboration reply");
    };
}

#[test]
fn switchboard_bot_codec_round_trips_and_rejects_positional_body() {
    use crate::{
        CentralCallReply, CentralLinkRpc, DataFrame, LinkFrame, TypedCallResult, encode_text,
    };
    use fleet_rpc::Envelope;
    use workspace_model::switchboard_bot_wire::{
        SwitchboardBotAnswer, SwitchboardBotHarnessKind, SwitchboardBotResult, SwitchboardBotState,
        SwitchboardBotView, SwitchboardBotViewParts,
    };

    assert_named_body(
        "switchboardBot",
        json!({
            "kind": "registerBot",
            "requestId": CORRELATION,
            "homeWorkspaces": [WORKSPACE],
            "displayName": "Deploy Bot",
            "harnessKind": "pi_durable"
        }),
        json!([
            "registerBot",
            CORRELATION,
            [WORKSPACE],
            "Deploy Bot",
            "pi_durable"
        ]),
    );

    let ts: workspace_model::Timestamp = "2026-12-03T10:00:00Z".parse().unwrap();
    let view = SwitchboardBotView::try_from(SwitchboardBotViewParts {
        bot_id: CORRELATION.parse().unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        display_name: "Deploy Bot".to_owned().try_into().unwrap(),
        harness_kind: SwitchboardBotHarnessKind::PiDurable,
        state: SwitchboardBotState::Active,
        registered_by_person_id: ORGANIZATION.parse().unwrap(),
        revoked_by_person_id: None,
        revoked_at: None,
        created_at: ts,
        updated_at: ts,
    })
    .unwrap();
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: CORRELATION.parse().unwrap(),
        result: Box::new(TypedCallResult::Answered {
            reply: super::SwitchboardBotRpc::reply(Envelope {
                target: ORGANIZATION.to_owned().try_into().unwrap(),
                body: Box::new(SwitchboardBotResult::Done {
                    answer: SwitchboardBotAnswer::Registered {
                        request_id: CORRELATION.parse().unwrap(),
                        bot: Box::new(view),
                    },
                }),
            }),
        }),
    });
    let encoded = encode_text(&frame, FrameDirection::ToRouter).unwrap();
    let decoded = decode_text(&encoded, FrameDirection::ToRouter).unwrap();
    assert_eq!(decoded, frame);
    let LinkFrame::Data(DataFrame::CentralCallReply { result, .. }) = decoded else {
        panic!("expected reply");
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::SwitchboardBot(_),
    } = *result
    else {
        panic!("expected switchboard bot reply");
    };
}
