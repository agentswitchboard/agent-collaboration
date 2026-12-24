//! V11 rows 5, 7, 8: real `agent-client-protocol` client library roundtrip, batch & cancel proofs.

use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, ProviderCancellation, QuestionAnswer,
    QuestionFieldAnswer, QuestionFieldId,
};
use serde_json::json;
use switchboard_approval_ports::{
    ApprovalHarnessPort, LocalApprovalRefusal, MacWaitCause, ProviderAskEnding, ReplyHandoverKind,
    ReplyKind, ReplySubmissionKind, WaitReleaseKind,
};

use acp_client_runtime::approval_bridge_support::{
    ConnectedWireFixture, SESSION, setup_with_behavior,
};

#[tokio::test]
async fn real_acp_client_roundtrips_permission_question_optional_form_and_refuses_plan() {
    let ConnectedWireFixture {
        client,
        mut peer,
        custody,
        harness,
        custody_values,
        run,
        turn,
        ..
    } = setup_with_behavior(std::sync::Arc::new(
        acp_client_runtime::test_behavior::WithQuestions(acp_provider_adapters::CursorAcpBehavior),
    ))
    .await;
    let _lease = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn, 1)
        .expect("lease");

    peer.send(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tool-1",
                "title": "Run shell",
                "kind": "execute",
                "status": "pending"
            }
        }
    }))
    .await;
    peer.sync().await;

    // 1. Permission request -> custody -> decided option 1 -> agent receives exact PermissionOptionId.
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": "tool-1", "title": "Run shell", "kind": "execute"},
            "options": [
                {"optionId": "allow-once-exact", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject-once-exact", "name": "Reject once", "kind": "reject_once"}
            ]
        }
    }))
    .await;
    let waits = custody.wait_admitted(1).await;
    let decider = DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099".parse().expect("id"),
    };
    let outcome = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[0].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(1).expect("opt 1"),
                by: decider.clone(),
            },
        }),
    ));
    assert_eq!(
        outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":10,"result":{"outcome":{"outcome":"selected","optionId":"allow-once-exact"}}})
    );

    // 2. Cursor question -> custody -> answered -> exact JSON.
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "cursor/ask_question",
        "params": {
            "toolCallId": "tool-1",
            "title": "Choose",
            "questions": [{
                "id": "q1",
                "prompt": "Pick one",
                "options": [{"id": "opt-a", "label": "A"}],
                "allowMultiple": false
            }]
        }
    }))
    .await;
    let waits = custody.wait_admitted(2).await;
    let q_outcome = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[1].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::Answered {
                    fields: vec![QuestionFieldAnswer {
                        field_id: QuestionFieldId::new(1).expect("f1"),
                        value: approval_request_protocol::QuestionAnswerValue::SelectedOptions {
                            selected_option_ids: vec![OfferedOptionId::new(1).expect("o1")],
                        },
                    }],
                },
                by: decider.clone(),
            },
        }),
    ));
    assert_eq!(
        q_outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":11,"result":{"outcome":{"outcome":"answered","answers":[{"questionId":"q1","selectedOptionIds":["opt-a"]}]}}})
    );

    // 3. All-optional session form answered with empty fields -> {"action":"accept","content":{}}.
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Optional form",
            "requestedSchema": {
                "type": "object",
                "properties": {"note": {"type": "string"}}
            }
        }
    }))
    .await;
    let waits = custody.wait_admitted(3).await;
    let form_outcome = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[2].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::Decided {
                answer: QuestionAnswer::Answered { fields: Vec::new() },
                by: decider,
            },
        }),
    ));
    assert_eq!(
        form_outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":12,"result":{"action":"accept","content":{}}})
    );

    // 4. Cursor plan approval NEVER crosses to custody.
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "cursor/create_plan",
        "params": {
            "toolCallId": "tool-1",
            "name": "Plan",
            "overview": "Steps",
            "plan": "# Plan",
            "todos": []
        }
    }))
    .await;
    let reply = peer.read().await;
    assert_eq!(reply["id"], 13);
    assert_eq!(reply["error"]["code"], -32601);
    assert_eq!(custody.admitted.lock().expect("lock").len(), 3);

    client.shutdown().await;
}

#[tokio::test]
async fn real_acp_client_batch_silent_release_ended_events_and_cancel_renumbering() {
    let ConnectedWireFixture {
        client,
        mut peer,
        custody,
        harness,
        custody_values,
        run,
        turn,
        ..
    } = setup_with_behavior(std::sync::Arc::new(
        acp_client_runtime::test_behavior::WithQuestions(acp_provider_adapters::CursorAcpBehavior),
    ))
    .await;
    let lease = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn, 1)
        .expect("lease");
    peer.send(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tool-b",
                "title": "Batch tool",
                "kind": "execute",
                "status": "pending"
            }
        }
    }))
    .await;
    peer.sync().await;

    // 1. Batch with two permission members [50, 51]:
    // Silently releasing 50 emits ZERO wire error for 50 AND unblocks sibling 51 in the EXACT
    // SAME BATCH on the live connection!
    peer.send(json!([
        {
            "jsonrpc": "2.0",
            "id": 50,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION,
                "toolCall": {"toolCallId": "tool-b", "title": "Batch member", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        },
        {
            "jsonrpc": "2.0",
            "id": 51,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION,
                "toolCall": {"toolCallId": "tool-b", "title": "Batch sibling", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        }
    ]))
    .await;
    let waits = custody.wait_admitted(2).await;
    harness.revoke_wait_binding(custody_values.revoke_wait_binding(waits[0].clone()));
    let release =
        harness.release_unstarted_wait(custody_values.release_unstarted_wait(waits[0].clone()));
    assert_eq!(release.kind(), WaitReleaseKind::ReleasedWithoutReply);
    let late = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[0].clone(),
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
    ));
    assert_eq!(late.kind(), ReplySubmissionKind::SlotGoneBeforeSubmission);

    // Sibling 51 in the SAME batch receives its real reply while the connection stays live,
    // and ZERO error frame for 50 appears on the wire!
    let decider = DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099".parse().expect("id"),
    };
    let sibling_outcome = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[1].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(1).expect("opt 1"),
                by: decider,
            },
        }),
    ));
    assert_eq!(
        sibling_outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!([{"jsonrpc":"2.0","id":51,"result":{"outcome":{"outcome":"selected","optionId":"allow"}}}])
    );

    // 2. Reused peer_id = 77: ambiguous $/cancel_request selects NONE even after the first finishes!
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 77,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": "tool-b", "title": "Shared id perm", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    }))
    .await;
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 77,
        "method": "cursor/ask_question",
        "params": {
            "toolCallId": "tool-b",
            "title": "Shared id q",
            "questions": [{"id": "q", "prompt": "?", "options": [{"id": "a", "label": "A"}]}]
        }
    }))
    .await;
    let waits = custody.wait_admitted(4).await;
    peer.send(json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": 77}
    }))
    .await;
    peer.sync().await;
    assert!(
        custody.ended.lock().expect("lock").is_empty(),
        "ambiguous cancel must select none"
    );

    // Finish first request (id 77 permission); because 77 was REUSED on this connection,
    // a late bare $/cancel_request(77) MUST still select NONE and never hit the successor!
    let _ = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[2].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Cancelled {
                reason: ProviderCancellation::RequesterGone {},
            },
        }),
    ));
    let _ = peer.read().await;
    peer.send(json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": 77}
    }))
    .await;
    peer.sync().await;
    assert!(
        custody.ended.lock().expect("lock").is_empty(),
        "reused peer_id cancel must never hit successor wait"
    );

    // 3. Unique never-reused peer_id = 88 -> $/cancel_request(88) emits AgentAskWithdrawn,
    // and silent release frees the claim so a subsequent id = 88 request is admitted!
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 88,
        "method": "cursor/ask_question",
        "params": {
            "toolCallId": "tool-b",
            "title": "Unique id q",
            "questions": [{"id": "q", "prompt": "?", "options": [{"id": "a", "label": "A"}]}]
        }
    }))
    .await;
    let waits = custody.wait_admitted(5).await;
    peer.send(json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": 88}
    }))
    .await;
    let withdrawn_id = custody
        .wait_ended_event(MacWaitCause::AgentAskWithdrawn)
        .await;
    assert_eq!(withdrawn_id, waits[4]);
    harness.revoke_wait_binding(custody_values.revoke_wait_binding(withdrawn_id.clone()));
    let single_release =
        harness.release_unstarted_wait(custody_values.release_unstarted_wait(withdrawn_id));
    assert_eq!(single_release.kind(), WaitReleaseKind::ReleasedWithoutReply);

    // Re-sending (id: 88, cursor/ask_question) after silent release MUST be admitted!
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 88,
        "method": "cursor/ask_question",
        "params": {
            "toolCallId": "tool-b",
            "title": "Re-admitted after silent release",
            "questions": [{"id": "q", "prompt": "?", "options": [{"id": "a", "label": "A"}]}]
        }
    }))
    .await;
    let waits = custody.wait_admitted(6).await;

    // 4. Explicit turn cancel (begin_cancel) emits TurnStopRequested for remaining waits of that turn!
    let cancel_auth = provider_session_machines::session_owner::DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: session_event_model::InputId::try_from("input-batch-cancel-1".to_owned())
            .expect("valid input id"),
        authorization_seq: 1,
        target: provider_session_machines::session_owner::AuthorizationTarget::ExistingTurn {
            turn,
        },
    };
    let _drain = client
        .owner_approval_bindings()
        .begin_cancel(SESSION, &cancel_auth)
        .expect("explicit turn cancel");
    let stopped_id = custody
        .wait_ended_event(MacWaitCause::TurnStopRequested)
        .await;
    assert!(stopped_id == waits[3] || stopped_id == waits[5]);
    drop(lease);

    client.shutdown().await;
}
