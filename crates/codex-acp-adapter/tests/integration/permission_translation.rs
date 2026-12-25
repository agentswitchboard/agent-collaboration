//! Exact native offers and answers at the custody hand-over, independent of ACP option ids.
use crate::native_approval_peer::NativeApprovalPeer;
use approval_request_protocol::{
    OfferedOptionId, OptionEffect, OptionLifetime, QuestionAnswer, QuestionAnswerValue,
    QuestionFieldAnswer, QuestionFieldId, TransientOptionStorage,
};
use codex_acp_adapter::{CodexAdmission, CodexApprovals, CodexTurn};
use serde_json::{Value, json};
use std::sync::Arc;
use switchboard_approval_ports::{
    ApprovalAsk, LocalApprovalRefusal, ProviderAskOffer, ReplyHandoverKind, ReplyKind,
    ReplySubmissionKind,
};

const THREAD: &str = "019f0000-0000-7000-8000-000000000040";
const TURN: &str = "019f0000-0000-7000-8000-000000000041";
const COMMAND: &str = "item/commandExecution/requestApproval";
const FILE: &str = "item/fileChange/requestApproval";
const PERMISSIONS: &str = "item/permissions/requestApproval";
const MCP: &str = "mcpServer/elicitation/request";
const QUESTION: &str = "item/tool/requestUserInput";
const SENT: ReplySubmissionKind =
    ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection);

fn reader() -> (CodexTurn, NativeApprovalPeer) {
    let approvals = CodexApprovals::default();
    let peer = NativeApprovalPeer::attach(
        &approvals,
        Arc::new(router_clock::ManualClock::new(
            "2030-01-01T10:00:00Z".parse().unwrap(),
        )),
    );
    let generation = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap();
    (
        approvals.accept_turn(&generation, THREAD, TURN).unwrap(),
        peer,
    )
}

fn callback(method: &str, mut params: Value) -> Value {
    params["threadId"] = json!(THREAD);
    params["turnId"] = json!(TURN);
    params["itemId"] = json!("tool");
    json!({"id":9223372036854775807_i64,"method":method,"params":params})
}

fn pending(method: &str, params: Value) -> (CodexTurn, NativeApprovalPeer, ApprovalAsk) {
    let (mut turn, mut peer) = reader();
    assert!(matches!(
        turn.admit(&callback(method, params)),
        CodexAdmission::Waiting(_)
    ));
    let ask = peer.asks.try_recv().unwrap();
    (turn, peer, ask)
}

fn decision(
    method: &str,
    params: Value,
    option: u8,
    expected: Result<Value, &'static str>,
) -> ApprovalAsk {
    let (mut turn, peer, ask) = pending(method, params);
    assert_eq!(peer.decide(&ask, option), SENT);
    let reply = turn.try_reply().unwrap();
    assert_eq!(reply.id, json!(9223372036854775807_i64));
    assert_eq!(reply.result, expected);
    assert!(turn.try_reply().is_none());
    ask
}

#[test]
fn native_choices_preserve_order_and_never_add_an_allowance() {
    let params = json!({"command":"cargo test","cwd":"/work","reason":"Validate the change","availableDecisions":["decline",{"acceptWithExecpolicyAmendment":{}},"accept",{"applyNetworkPolicyAmendment":{}},"cancel"]});
    let ask = decision(COMMAND, params.clone(), 2, Ok(json!({"decision":"accept"})));
    let ProviderAskOffer::ProviderApproval { offer } = ask.offer() else {
        panic!("expected approval")
    };
    let description = offer.description.as_ref().unwrap().as_str();
    assert!(
        description.contains("cargo test")
            && description.contains("Validate the change")
            && description.contains("/work")
    );
    assert_eq!(offer.options.as_slice().len(), 2);
    assert_eq!(offer.options.as_slice()[0].effect, OptionEffect::Decline);
    decision(
        COMMAND,
        params.clone(),
        1,
        Ok(json!({"decision":"decline"})),
    );
    decision(
        COMMAND,
        params,
        3,
        Err("Approval answer does not match the request"),
    );
    decision(
        COMMAND,
        json!({"availableDecisions":["accept","cancel"]}),
        2,
        Ok(json!({"decision":"decline"})),
    );
    let (mut turn, _peer) = reader();
    assert_eq!(
        turn.admit(&callback(
            COMMAND,
            json!({"availableDecisions":["acceptForSession","cancel"]})
        )),
        CodexAdmission::Denied("Codex did not offer one-time approval")
    );
}

#[test]
fn a_long_command_keeps_network_and_extra_permissions_visible() {
    let (_, _, ask) = pending(
        COMMAND,
        json!({
            "command":"x".repeat(3000),
            "networkApprovalContext":{"host":"example.test"},
            "additionalPermissions":{"fileSystem":{"write":["/work/output"]}},
            "grantRoot":"/work",
            "reason":"Build",
            "cwd":"/repo",
            "environmentId":"local"
        }),
    );
    let offer = NativeApprovalPeer::approval_offer(&ask).unwrap();
    let text = offer.description.as_ref().unwrap().as_str();
    assert!(text.starts_with("Network request:"));
    let mut remaining = text;
    for expected in [
        "example.test",
        "Additional permissions:",
        "/work/output",
        "Requested write root: /work",
        "Reason: Build",
        "Working directory: /repo",
        "Environment: local",
        "Command: xxx",
    ] {
        remaining = remaining.split_once(expected).expect("display order").1;
    }
    assert_eq!(text.chars().count(), 2_000);
    assert!(text.ends_with('…'));
}

#[test]
fn file_preview_is_scoped_to_the_item_and_turn_and_never_changes_replay_identity() {
    let (mut turn, mut peer) = reader();
    let mut item = json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,
        "item":{"type":"fileChange","id":"tool","changes":[{"path":"original","kind":{"type":"add"},"diff":"+first"}]}}});
    turn.observe_file_change(&item);
    for field in ["threadId", "turnId"] {
        let mut foreign = item.clone();
        foreign["params"][field] = json!("another");
        foreign["params"]["item"]["changes"][0]["path"] = json!("foreign");
        turn.observe_file_change(&foreign);
    }
    let mut request = callback(FILE, json!({}));
    let CodexAdmission::Waiting(wait) = turn.admit(&request) else {
        panic!("file approval missing")
    };
    let first = peer.asks.try_recv().unwrap();
    let offer = NativeApprovalPeer::approval_offer(&first).unwrap();
    assert_eq!(offer.subject.as_ref().unwrap().as_str(), "original");
    assert_eq!(
        offer.description.as_ref().unwrap().as_str(),
        "original added\n\nDiff for original\n+first"
    );
    item["method"] = json!("item/completed");
    turn.observe_file_change(&item);
    assert_eq!(turn.admit(&request), CodexAdmission::Replay(wait));
    assert!(peer.asks.try_recv().is_err());
    request["id"] = json!(2);
    assert!(matches!(turn.admit(&request), CodexAdmission::Waiting(_)));
    let next = peer.asks.try_recv().unwrap();
    let offer = NativeApprovalPeer::approval_offer(&next).unwrap();
    assert_eq!(
        offer.description.as_ref().unwrap().as_str(),
        "Codex did not say which files"
    );
}

#[test]
fn file_and_command_offers_use_verified_session_lifetimes() {
    for method in [FILE, COMMAND] {
        for (option, name) in [(1, "accept"), (2, "acceptForSession"), (3, "decline")] {
            let ask = decision(method, json!({}), option, Ok(json!({"decision":name})));
            let ProviderAskOffer::ProviderApproval { offer } = ask.offer() else {
                panic!("approval")
            };
            assert_eq!(
                offer.options.as_slice()[1].lasts,
                OptionLifetime::ThisSession {
                    kept: TransientOptionStorage::AgentMemory
                }
            );
        }
    }
}

#[test]
fn missing_answers_cannot_look_like_a_person_declined_or_cross_generations() {
    let (mut turn, peer, ask) = pending(FILE, json!({}));
    assert_eq!(peer.expire(&ask), SENT);
    assert_eq!(
        turn.try_reply().unwrap().result,
        Err("Approval request timed out")
    );
    assert_eq!(
        peer.decide(&ask, 1),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    let (mut turn, peer, ask) = pending(COMMAND, json!({}));
    assert_eq!(
        peer.submit(&ask, ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom)),
        SENT
    );
    assert_eq!(
        turn.try_reply().unwrap().result,
        Err("Approval holder has no room")
    );
    let (mut turn, mut peer, ask) = pending(FILE, json!({}));
    turn.connection_lost();
    assert_eq!(
        peer.ends.try_recv().unwrap(),
        (
            ask.waiting_request().clone(),
            switchboard_approval_ports::MacWaitCause::AgentConnectionLost
        )
    );
    assert_eq!(
        peer.decide(&ask, 1),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    assert!(turn.try_reply().is_none());
}

#[test]
fn additional_permissions_request_exposes_profile_and_maps_each_decision() {
    let permissions =
        json!({"network":{"enabled":true},"fileSystem":{"read":[],"write":["/tmp/project"]}});
    for (option, scope, grant) in [
        (1, "turn", permissions.clone()),
        (2, "session", permissions.clone()),
        (3, "turn", json!({})),
    ] {
        let ask = decision(
            PERMISSIONS,
            json!({"permissions":permissions,"reason":"write proof"}),
            option,
            Ok(json!({"permissions":grant,"scope":scope})),
        );
        let ProviderAskOffer::ProviderApproval { offer } = ask.offer() else {
            panic!("approval")
        };
        let text = offer.description.as_ref().unwrap().as_str();
        assert!(
            text.contains("Requested permissions:")
                && text.contains("/tmp/project")
                && text.contains("\"enabled\": true")
        );
        assert!(matches!(
            offer.options.as_slice()[0].lasts,
            OptionLifetime::ThisTurn { .. }
        ));
        assert!(matches!(
            offer.options.as_slice()[1].lasts,
            OptionLifetime::ThisSession { .. }
        ));
    }
}

#[test]
fn mcp_tool_session_persistence_requires_an_explicit_offer() {
    let mut params = json!({"serverName":"third-party","mode":"form","message":"Approve?","_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"write","persist":"always"}});
    decision(MCP, params.clone(), 1, Ok(json!({"action":"accept"})));
    decision(MCP, params.clone(), 2, Ok(json!({"action":"decline"})));
    for persist in [json!("session"), json!(["session", "always"])] {
        params["_meta"]["persist"] = persist;
        decision(
            MCP,
            params.clone(),
            2,
            Ok(json!({"action":"accept","_meta":{"persist":"session"}})),
        );
        decision(MCP, params.clone(), 3, Ok(json!({"action":"decline"})));
    }
}

#[test]
fn native_questions_and_forms_restore_names_and_values_or_decline() {
    let question = json!({"questions":[{"id":"destination","header":"Where","question":"Pick one","options":[{"label":"Staging","description":"Preview"},{"label":"Live","description":"Public"}]}]});
    let form = json!({"serverName":"external","mode":"form","message":"Pick one","requestedSchema":{"type":"object","properties":{"destination":{"type":"string","oneOf":[{"const":"stage","title":"Staging"},{"const":"prod","title":"Live"}]}},"required":["destination"]}});
    for (method, params, yes, no) in [
        (
            QUESTION,
            question,
            json!({"answers":{"destination":{"answers":["Live"]}}}),
            json!({"answers":{}}),
        ),
        (
            MCP,
            form,
            json!({"action":"accept","content":{"destination":"prod"}}),
            json!({"action":"decline"}),
        ),
    ] {
        for (answer, expected) in [
            (
                QuestionAnswer::Answered {
                    fields: vec![QuestionFieldAnswer {
                        field_id: QuestionFieldId::new(1).unwrap(),
                        value: QuestionAnswerValue::SelectedOptions {
                            selected_option_ids: vec![OfferedOptionId::new(2).unwrap()],
                        },
                    }],
                },
                yes,
            ),
            (QuestionAnswer::Declined {}, no),
        ] {
            let (mut reader, peer, ask) = pending(method, params.clone());
            assert_eq!(peer.answer(&ask, answer), SENT);
            assert_eq!(reader.try_reply().unwrap().result, Ok(expected));
        }
    }
}

#[test]
fn unsupported_forms_and_secret_questions_do_not_reach_custody() {
    let (mut turn, mut peer) = reader();
    for callback in [
        callback(
            MCP,
            json!({"serverName":"external","mode":"form","message":"Notes","requestedSchema":{"type":"object","properties":{"note":{"type":"string","maxLength":10}}}}),
        ),
        callback(
            QUESTION,
            json!({"questions":[{"id":"secret","header":"Secret","isSecret":true,"question":"Enter"}]}),
        ),
    ] {
        assert!(turn.handle_callback(&callback).unwrap().result.is_err());
        assert!(peer.asks.try_recv().is_err());
    }
}

#[test]
fn optional_form_answers_preserve_empty_content_booleans_and_multi_select_values() {
    let form = json!({"serverName":"fixture","mode":"form","message":"Select","requestedSchema":{"type":"object","properties":{
        "enabled":{"type":"boolean"},
        "names":{"type":"array","items":{"type":"string","enum":["green","blue","red"]},"minItems":1,"maxItems":2},
        "note":{"type":"string"}
    }}});
    let select = |ids: Vec<u8>| QuestionFieldAnswer {
        field_id: QuestionFieldId::new(2).unwrap(),
        value: QuestionAnswerValue::SelectedOptions {
            selected_option_ids: ids
                .into_iter()
                .map(|id| OfferedOptionId::new(id).unwrap())
                .collect(),
        },
    };
    for (fields, expected) in [
        (vec![], Ok(json!({"action":"accept","content":{}}))),
        (
            vec![
                QuestionFieldAnswer {
                    field_id: QuestionFieldId::new(3).unwrap(),
                    value: QuestionAnswerValue::Text {
                        value: "done".into(),
                    },
                },
                select(vec![2, 1]),
                QuestionFieldAnswer {
                    field_id: QuestionFieldId::new(1).unwrap(),
                    value: QuestionAnswerValue::Boolean { value: false },
                },
            ],
            Ok(
                json!({"action":"accept","content":{"enabled":false,"names":["blue","green"],"note":"done"}}),
            ),
        ),
        (
            vec![select(vec![1, 2, 3])],
            Err("Approval answer does not match the request"),
        ),
        (
            vec![select(vec![4])],
            Err("Approval answer does not match the request"),
        ),
    ] {
        let (mut reader, peer, ask) = pending(MCP, form.clone());
        assert_eq!(peer.answer(&ask, QuestionAnswer::Answered { fields }), SENT);
        assert_eq!(reader.try_reply().unwrap().result, expected);
    }
}

#[test]
fn large_tool_display_fields_are_clipped_with_a_visible_mark() {
    use approval_request_protocol::{
        DESCRIPTION_MAX_CHARACTERS, SUBJECT_MAX_CHARACTERS, TITLE_MAX_CHARACTERS,
    };
    let long = "λ".repeat(DESCRIPTION_MAX_CHARACTERS + 1);
    let (_, _, ask) = pending(
        MCP,
        json!({"serverName":"fixture","mode":"form","message":long,
        "_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":long}}),
    );
    let ProviderAskOffer::ProviderApproval { offer } = ask.offer() else {
        panic!("expected approval")
    };
    for (text, limit) in [
        (offer.title.as_str(), TITLE_MAX_CHARACTERS),
        (
            offer.description.as_ref().unwrap().as_str(),
            DESCRIPTION_MAX_CHARACTERS,
        ),
        (
            offer.subject.as_ref().unwrap().as_str(),
            SUBJECT_MAX_CHARACTERS,
        ),
    ] {
        assert_eq!(text.chars().count(), limit);
        assert!(text.ends_with('…'));
    }
}
