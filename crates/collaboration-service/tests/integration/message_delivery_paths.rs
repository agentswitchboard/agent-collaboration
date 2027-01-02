#[path = "../support/message_backend_fixture.rs"]
mod message_backend_fixture;
use collaboration_protocol::{DeliveryClientReceipt, MessageDelivery, NativeSendAcceptance};
use message_backend_fixture::{
    MessageScenario, NativeReply, NativeStep, exercise, exercise_host_text, outcome_data, read,
};
use serde_json::json;

/// An inbox notice: Host-composed text with no router link for the link check to find.
const NOTICE: &str = "You have 1 new message. Read them with message_inbox.";

fn resume_idle() -> NativeStep {
    NativeStep {
        method: "thread/resume",
        reply: NativeReply::Result(
            json!({"thread":{"id":"target","status":{"type":"idle"},"turns":[]}}),
        ),
    }
}

#[tokio::test]
async fn host_text_without_a_router_link_starts_an_idle_thread() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Auto,
            steps: vec![
                read("idle"),
                resume_idle(),
                NativeStep {
                    method: "turn/start",
                    reply: NativeReply::ResultThenNotification {
                        result: json!({"turn":{"id":"notice-turn"}}),
                        notification: json!({
                            "method": "turn/completed",
                            "params": {
                                "threadId": "target",
                                "turn": {"id": "notice-turn", "status": "completed"}
                            }
                        }),
                    },
                },
            ],
        },
        NOTICE,
    )
    .await
    .unwrap();
    let receipt = result.unwrap();
    assert!(matches!(
        receipt.client,
        Some(DeliveryClientReceipt::CodexAppServer(
            collaboration_protocol::NativeSendReceipt {
                acceptance: NativeSendAcceptance::NativeInputAccepted { .. },
                ..
            }
        ))
    ));
    assert_eq!(requests.len(), 3);
    assert!(requests[2]["params"].to_string().contains(NOTICE));
}

#[tokio::test]
async fn host_text_steers_the_exact_active_turn() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Auto,
            steps: vec![
                read("active"),
                NativeStep {
                    method: "thread/turns/list",
                    reply: NativeReply::Result(
                        json!({"data":[{"id":"active-turn","status":"inProgress"}],"nextCursor":null,"backwardsCursor":null}),
                    ),
                },
                NativeStep {
                    method: "turn/steer",
                    reply: NativeReply::Result(json!({"turnId":"active-turn"})),
                },
            ],
        },
        NOTICE,
    )
    .await
    .unwrap();
    assert_eq!(outcome_data(result).unwrap()["kind"], "steered");
    assert_eq!(requests[2]["params"]["expectedTurnId"], "active-turn");
    assert!(requests[2]["params"].to_string().contains(NOTICE));
}

/// An active thread, its exact in-progress turn, then `reply` to the `turn/steer` request.
fn active_steer(reply: NativeReply) -> Vec<NativeStep> {
    vec![
        read("active"),
        NativeStep {
            method: "thread/turns/list",
            reply: NativeReply::Result(
                json!({"data":[{"id":"active-turn","status":"inProgress"}],"nextCursor":null,"backwardsCursor":null}),
            ),
        },
        NativeStep {
            method: "turn/steer",
            reply,
        },
    ]
}

#[tokio::test]
async fn host_text_steer_that_codex_rejects_is_a_typed_turn_steer_refusal() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Steer,
            steps: active_steer(NativeReply::Reject),
        },
        NOTICE,
    )
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "rejected");
    assert_eq!(outcome["nativeFailure"]["operation"], "turn/steer");
    assert_eq!(outcome["nativeFailure"]["stage"], "steer");
    assert_eq!(outcome["nativeFailure"]["cause"], "nativeRejected");
    assert_eq!(outcome["nativeFailure"]["submission"], "rejected");
    assert_eq!(requests.len(), 3, "no retry after the steer refusal");
}

#[tokio::test]
async fn host_text_steer_whose_active_turn_already_ended_is_a_typed_missing_turn_refusal() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Steer,
            steps: vec![
                read("active"),
                NativeStep {
                    method: "thread/turns/list",
                    reply: NativeReply::Result(
                        json!({"data":[{"id":"ended-turn","status":"completed"}],"nextCursor":null,"backwardsCursor":null}),
                    ),
                },
            ],
        },
        NOTICE,
    )
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "rejected");
    assert_eq!(outcome["nativeFailure"]["operation"], "thread/turns/list");
    assert_eq!(outcome["nativeFailure"]["stage"], "steer");
    assert_eq!(outcome["nativeFailure"]["cause"], "missingActiveTurn");
    assert_eq!(outcome["nativeFailure"]["submission"], "notDispatched");
    assert_eq!(requests.len(), 2, "no steer is sent without an active turn");
}

#[tokio::test]
async fn host_text_steer_with_a_malformed_receipt_stays_unknown() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Steer,
            steps: active_steer(NativeReply::Result(json!({}))),
        },
        NOTICE,
    )
    .await
    .unwrap();
    assert_eq!(outcome_data(result).unwrap()["kind"], "unknown");
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn host_text_steer_on_an_idle_thread_is_not_submitted() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Steer,
            steps: vec![read("idle")],
        },
        NOTICE,
    )
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "notSubmitted");
    assert_eq!(outcome["reason"], "noActiveTurn");
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn host_text_with_a_lost_start_receipt_is_unknown_and_never_replayed() {
    let (result, requests) = exercise_host_text(
        MessageScenario {
            delivery: MessageDelivery::Auto,
            steps: vec![
                read("idle"),
                resume_idle(),
                NativeStep {
                    method: "turn/start",
                    reply: NativeReply::Disconnect,
                },
            ],
        },
        NOTICE,
    )
    .await
    .unwrap();
    assert_eq!(outcome_data(result).unwrap()["kind"], "unknown");
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn explicit_queue_refuses_missing_permissions_without_resume_or_enqueue() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Queue,
        steps: vec![read("notLoaded")],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "notSubmitted");
    assert_eq!(
        outcome["reason"],
        "Saved Codex permissions could not be verified"
    );
    assert_eq!(requests.len(), 1);
}
#[tokio::test]
async fn unload_after_loaded_admission_preserves_queue_acceptance_without_compensation() {
    // Arrange: native residency changes after the metadata check, before its queue receipt.
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Queue,
        steps: vec![
            read("idle"),
            NativeStep {
                method: "thread/queue/add",
                reply: NativeReply::NotificationThenResult {
                    notification: json!({"method":"thread/status/changed","params":{
                        "threadId":"target","status":{"type":"notLoaded"}}}),
                    result: json!({"queuedSubmission":{"id":"accepted-while-unloaded"}}),
                },
            },
        ],
    })
    .await
    .unwrap();
    // Assert: a loaded-at-admission check is not falsely presented as a residency lease.
    let receipt = result.unwrap();
    let Some(DeliveryClientReceipt::CodexAppServer(native)) = receipt.client else {
        panic!("queued delivery lost its native receipt");
    };
    assert!(
        matches!(native.acceptance, NativeSendAcceptance::QueueAccepted { submission_id }
        if String::from(submission_id.clone()) == "accepted-while-unloaded")
    );
    assert!(matches!(
        native.resume_effect,
        collaboration_protocol::AcceptedResumeEffect::NotRequested
    ));
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1]["params"]["clientUserMessageId"],
        serde_json::to_value(native.client_user_message_id).unwrap()
    );
    // The fixture additionally rejects any extra resume, start, queue deletion or replay.
}
#[tokio::test]
async fn auto_loaded_start_rejection_preserves_effect() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Auto,
        steps: vec![
            read("idle"),
            resume_idle(),
            NativeStep {
                method: "turn/start",
                reply: NativeReply::Reject,
            },
        ],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "rejected");
    assert_eq!(outcome["reason"], "unknown");
    assert_eq!(outcome["nextAction"], "retryLater");
    assert_eq!(outcome["clientCode"], -32602);
    assert_eq!(requests.len(), 3);
    assert!(
        requests[2]["params"]["clientUserMessageId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
}

#[tokio::test]
async fn foreign_writer_start_returns_actionable_typed_rejection_without_retry() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Auto,
        steps: vec![
            read("idle"),
            resume_idle(),
            NativeStep {
                method: "turn/start",
                reply: NativeReply::RejectWith {
                    code: -32600,
                    message: "thread target already has an active writer",
                },
            },
        ],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "rejected");
    assert_eq!(outcome["reason"], "heldByAnotherClient");
    assert_eq!(outcome["nextAction"], "messageFromHoldingCodexClient");
    assert_eq!(
        outcome["detail"],
        "Message it from the Codex client that holds it."
    );
    assert_eq!(outcome["clientCode"], -32600);
    assert_eq!(requests.len(), 3, "no retry after writer refusal");
}
#[tokio::test]
async fn lost_start_receipt_is_unknown_and_never_replayed() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Auto,
        steps: vec![
            read("idle"),
            resume_idle(),
            NativeStep {
                method: "turn/start",
                reply: NativeReply::Disconnect,
            },
        ],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "unknown");
    assert_eq!(requests.len(), 3);
    assert!(requests[2]["params"]["clientUserMessageId"].is_string());
}
#[tokio::test]
async fn auto_active_steers_exact_turn_without_loading_history() {
    let (result, requests) = exercise(MessageScenario { delivery:MessageDelivery::Auto, steps:vec![read("active"),
        NativeStep { method:"thread/turns/list", reply:NativeReply::Result(json!({"data":[{"id":"active-turn","status":"inProgress"}],"nextCursor":null,"backwardsCursor":null})) },
        NativeStep { method:"turn/steer", reply:NativeReply::Result(json!({"turnId":"active-turn"})) },
    ] }).await.unwrap();
    assert!(matches!(
        result.unwrap().client,
        Some(DeliveryClientReceipt::CodexAppServer(
            collaboration_protocol::NativeSendReceipt {
                acceptance: NativeSendAcceptance::SteerAccepted { .. },
                ..
            }
        ))
    ));
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[1]["params"],
        json!({
            "threadId": "target",
            "limit": 1,
            "sortDirection": "desc",
            "itemsView": "notLoaded"
        })
    );
    assert_eq!(requests[2]["params"]["expectedTurnId"], "active-turn");
}
#[tokio::test]
async fn explicit_steer_rejects_idle_without_starting_work() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Steer,
        steps: vec![read("idle")],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["kind"], "notSubmitted");
    assert_eq!(outcome["reason"], "noActiveTurn");
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn malformed_read_keeps_local_failure_facts_in_the_route_result() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Auto,
        steps: vec![NativeStep {
            method: "thread/read",
            reply: NativeReply::Result(
                json!({"thread":{"id":"wrong-thread","status":{"type":"idle"}}}),
            ),
        }],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["reason"], "localRejection");
    assert_eq!(outcome["nativeFailure"]["operation"], "thread/read");
    assert_eq!(outcome["nativeFailure"]["stage"], "inspect");
    assert_eq!(outcome["nativeFailure"]["cause"], "invalidThreadResponse");
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn missing_native_method_keeps_unsupported_capability_and_redacts_backend_detail() {
    let (result, requests) = exercise(MessageScenario {
        delivery: MessageDelivery::Auto,
        steps: vec![
            read("idle"),
            resume_idle(),
            NativeStep {
                method: "turn/start",
                reply: NativeReply::RejectWith {
                    code: -32601,
                    message: "missing method; PRIVATE BACKEND DETAIL",
                },
            },
        ],
    })
    .await
    .unwrap();
    let outcome = outcome_data(result).unwrap();
    assert_eq!(outcome["reason"], "unsupportedCapability");
    assert_eq!(outcome["clientCode"], -32601);
    assert_eq!(outcome["nativeFailure"]["operation"], "turn/start");
    assert_eq!(outcome["nativeFailure"]["stage"], "start");
    assert_eq!(outcome["nativeFailure"]["cause"], "nativeRejected");
    assert!(!outcome.to_string().contains("PRIVATE BACKEND DETAIL"));
    assert_eq!(requests.len(), 3);
}
