use crate::{FrameDirection, ProtocolError, decode_text};
use serde_json::{Value, json};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000d201";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d202";
const CORRELATION: &str = "019f0000-0000-7000-8000-00000000d203";
const SESSION: &str = "019f0000-0000-7000-8000-00000000d204";

#[test]
fn person_approval_listing_session_filter_is_optional_and_strict() {
    use super::ListPersonApprovals;
    let decode = |body: Value| serde_json::from_value::<ListPersonApprovals>(body);

    // Omitted and explicit null both list every session's requests.
    for body in [
        json!({"filter":"waiting"}),
        json!({"filter":"waiting","sessionId":null}),
    ] {
        assert_eq!(decode(body.clone()).unwrap().session_id, None, "{body}");
    }
    let scoped = decode(json!({"filter":"all","sessionId":SESSION})).unwrap();
    assert_eq!(scoped.session_id, Some(SESSION.parse().unwrap()));
    assert_eq!(
        serde_json::to_value(&scoped).unwrap(),
        json!({"filter":"all","sessionId":SESSION,"limit":50})
    );
    let unscoped = decode(json!({"filter":"all"})).unwrap();
    assert_eq!(
        serde_json::to_value(&unscoped).unwrap(),
        json!({"filter":"all","limit":50})
    );

    for limit in [
        json!(0),
        json!(101),
        json!(-1),
        json!(1.5),
        json!(65536),
        json!(null),
    ] {
        let body = json!({"filter":"all","limit":limit});
        assert!(decode(body.clone()).is_err(), "{limit}");
        let frame = json!({"kind":"callCentral","correlationId":CORRELATION,
            "request":{"call":"listPersonApprovals","envelope":{"target":ORGANIZATION, "body":body}}});
        assert!(
            matches!(
                decode_text(&frame.to_string(), FrameDirection::ToCentral),
                Err(ProtocolError::Json(_))
            ),
            "{limit}"
        );
    }

    // A malformed session id and the snake_case spelling are refused.
    for body in [
        json!({"filter":"waiting","sessionId":""}),
        json!({"filter":"waiting","sessionId":"not-a-session"}),
        json!({"filter":"waiting","sessionId":"019f0000-0000-4000-8000-00000000d204"}),
        json!({"filter":"waiting","session_id":SESSION}),
    ] {
        assert!(decode(body.clone()).is_err(), "{body}");
    }
    assert_named_body(
        "listPersonApprovals",
        json!({"filter":"waiting","sessionId":SESSION}),
        json!(["waiting", null, SESSION]),
    );
}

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
fn workspace_bot_codec_round_trips_and_rejects_positional_body() {
    use crate::{
        CentralCall, CentralCallReply, CentralLinkRpc, DataFrame, LinkFrame, TypedCallResult,
        encode_text,
    };
    use fleet_rpc::Envelope;
    use workspace_model::workspace_bot_wire::{
        BotHarnessSubmission, WorkspaceBotAnswer, WorkspaceBotHarnessKind, WorkspaceBotOperation,
        WorkspaceBotResult, WorkspaceBotState, WorkspaceBotView, WorkspaceBotViewParts,
    };

    let register_body = json!({
        "kind": "registerBot",
        "requestId": CORRELATION,
        "homeWorkspaces": [WORKSPACE],
        "displayName": "Deploy Bot",
        "harnessKind": "pi_durable"
    });
    assert_named_body(
        "workspaceBot",
        register_body.clone(),
        json!([
            "registerBot",
            CORRELATION,
            [WORKSPACE],
            "Deploy Bot",
            "pi_durable"
        ]),
    );

    let request_wire = json!({
        "kind": "callCentral",
        "correlationId": CORRELATION,
        "request": {
            "call": "workspaceBot",
            "envelope": {
                "target": ORGANIZATION,
                "body": register_body
            }
        }
    });
    let expected_request = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: CORRELATION.parse().unwrap(),
        request: Box::new(super::WorkspaceBotRpc::request(Envelope {
            target: ORGANIZATION.to_owned().try_into().unwrap(),
            body: WorkspaceBotOperation::RegisterBot {
                request_id: CORRELATION.parse().unwrap(),
                home_workspaces: vec![WORKSPACE.parse().unwrap()],
                display_name: "Deploy Bot".to_owned().try_into().unwrap(),
                harness_kind: BotHarnessSubmission::PiDurable,
            },
        })),
    });
    let decoded_request =
        decode_text(&request_wire.to_string(), FrameDirection::ToCentral).unwrap();
    assert_eq!(decoded_request, expected_request);
    assert!(matches!(
        &decoded_request,
        LinkFrame::Data(DataFrame::CallCentral { request, .. })
            if matches!(request.as_ref(), CentralCall::WorkspaceBot(_))
    ));
    let emitted_request = encode_text(&expected_request, FrameDirection::ToCentral).unwrap();
    let emitted_request_json: Value = serde_json::from_str(&emitted_request).unwrap();
    assert_eq!(emitted_request_json["request"]["call"], "workspaceBot");
    assert_eq!(emitted_request_json, request_wire);

    let mut retired_request_wire = request_wire;
    retired_request_wire["request"]["call"] = json!("switchboardBot");
    let retired_request = decode_text(&retired_request_wire.to_string(), FrameDirection::ToCentral);
    assert!(
        matches!(
            retired_request,
            Err(ProtocolError::UnknownTypedCall { ref correlation_id })
                if correlation_id == &CORRELATION.parse().unwrap()
        ),
        "retired switchboardBot call discriminant must refuse as UnknownTypedCall without an alias: {retired_request:?}"
    );

    let ts: workspace_model::Timestamp = "2026-12-03T10:00:00Z".parse().unwrap();
    let view = WorkspaceBotView::try_from(WorkspaceBotViewParts {
        bot_id: CORRELATION.parse().unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        display_name: "Deploy Bot".to_owned().try_into().unwrap(),
        harness_kind: WorkspaceBotHarnessKind::PiDurable,
        state: WorkspaceBotState::Active,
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
            reply: super::WorkspaceBotRpc::reply(Envelope {
                target: ORGANIZATION.to_owned().try_into().unwrap(),
                body: Box::new(WorkspaceBotResult::Done {
                    answer: WorkspaceBotAnswer::Registered {
                        request_id: CORRELATION.parse().unwrap(),
                        bot: Box::new(view),
                    },
                }),
            }),
        }),
    });
    let encoded = encode_text(&frame, FrameDirection::ToRouter).unwrap();
    let encoded_json: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(encoded_json["result"]["reply"]["call"], "workspaceBot");

    let decoded = decode_text(&encoded, FrameDirection::ToRouter).unwrap();
    assert_eq!(decoded, frame);
    let LinkFrame::Data(DataFrame::CentralCallReply { result, .. }) = decoded else {
        panic!("expected reply");
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::WorkspaceBot(_),
    } = *result
    else {
        panic!("expected workspace bot reply");
    };

    let mut retired_reply_wire = encoded_json;
    retired_reply_wire["result"]["reply"]["call"] = json!("switchboardBot");
    let retired_reply = decode_text(&retired_reply_wire.to_string(), FrameDirection::ToRouter);
    assert!(
        matches!(retired_reply, Err(ProtocolError::Json(_))),
        "retired switchboardBot reply discriminant must refuse decode without an alias, got {retired_reply:?}"
    );
}

#[test]
fn approval_page_limit_accepts_exactly_one_through_one_hundred() {
    use super::{InvalidPersonApprovalPageLimit, PersonApprovalPageLimit};
    use hegel::generators as gs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let accepted = AtomicUsize::new(0);
    let refused = AtomicUsize::new(0);
    hegel::Hegel::new(|case: hegel::TestCase| {
        for value in [
            case.draw(gs::integers::<u16>()),
            case.draw(gs::integers::<u16>().max_value(101)),
        ] {
            let decoded = serde_json::from_value::<PersonApprovalPageLimit>(json!(value));
            let result = PersonApprovalPageLimit::try_from(value);
            if (1..=100).contains(&value) {
                let limit = result.unwrap();
                assert_eq!(decoded.unwrap(), limit);
                assert_eq!(u16::from(limit), value);
                assert_eq!(serde_json::to_value(limit).unwrap(), json!(value));
                accepted.fetch_add(1, Ordering::Relaxed);
            } else {
                assert_eq!(result, Err(InvalidPersonApprovalPageLimit));
                assert!(decoded.is_err());
                refused.fetch_add(1, Ordering::Relaxed);
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    let counts = (accepted.into_inner(), refused.into_inner());
    eprintln!("limits accepted/refused {counts:?}");
    assert!(counts.0 > 0 && counts.1 > 0);
}
