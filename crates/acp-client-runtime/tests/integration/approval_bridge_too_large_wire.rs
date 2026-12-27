//! Wire proof that asks exceeding the link size budget (`APPROVAL_OFFER_MAX_BYTES`
//! / `QUESTION_OFFER_MAX_BYTES`) end immediately with the agent's words on both
//! `ErrorCarriesReason` and `CancelledThenMessage` carriers, never admit to custody,
//! and never fall through to legacy clipping or managed policy.

use std::sync::Arc;

use acp_client_runtime::{NoAnswerCarrier, UnansweredAskKind, approval_bridge::NoAnswerReason};
use approval_request_protocol::{APPROVAL_OFFER_MAX_BYTES, QUESTION_OFFER_MAX_BYTES};
use serde_json::{Value, json};

use crate::{
    approval_bridge_support::{OutsideCustody, SESSION, setup_connected_client_of},
    test_behavior::NoAnswerCarrierBehavior,
};

const PASSES_ERRORS_ON: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::ErrorCarriesReason,
    question: NoAnswerCarrier::CancelledThenMessage,
};
const CALLS_ALL_A_DENIAL: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::CancelledThenMessage,
    question: NoAnswerCarrier::CancelledThenMessage,
};

fn cancelled(id: u64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
}

#[tokio::test]
async fn oversized_asks_end_with_their_size_and_never_enter_custody_or_clip() {
    let huge_cmd = "z".repeat(APPROVAL_OFFER_MAX_BYTES + 128);
    for (behavior, expects_error) in [(PASSES_ERRORS_ON, true), (CALLS_ALL_A_DENIAL, false)] {
        let mut fixture =
            setup_connected_client_of(Arc::new(behavior), OutsideCustody::ManagedRefusal).await;
        let lease = fixture
            .client
            .owner_approval_bindings()
            .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
            .expect("lease");
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0", "id": 21, "method": "session/request_permission",
                "params": {
                    "sessionId": SESSION,
                    "toolCall": {
                        "toolCallId": "tool-huge",
                        "title": "Huge command",
                        "kind": "execute",
                        "rawInput": {"command": huge_cmd}
                    },
                    "options": [
                        {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
                    ]
                }
            }))
            .await;
        let answered = fixture.peer.read().await;
        fixture.peer.sync().await;
        assert_eq!(
            fixture
                .managed_cancel_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "oversized permission must never fall through to legacy policy"
        );
        if expects_error {
            assert_eq!(answered["error"]["code"], -32000);
            let msg = answered["error"]["message"]
                .as_str()
                .expect("error message");
            assert!(
                msg.contains("at most 1 MB")
                    && msg.contains("nobody was asked")
                    && msg.contains("Split it"),
                "msg: {msg}"
            );
            assert!(fixture.unanswered_asks.ended().is_empty());
        } else {
            assert_eq!(answered, cancelled(21));
            let ended = fixture.unanswered_asks.ended();
            assert_eq!(ended.len(), 1);
            assert!(matches!(
                ended[0].reason,
                NoAnswerReason::TooLarge { bytes } if bytes > APPROVAL_OFFER_MAX_BYTES
            ));
        }
        drop(lease);
        fixture.client.shutdown().await;
    }

    // Oversized ACP form elicitation (> QUESTION_OFFER_MAX_BYTES).
    {
        let mut fixture =
            setup_connected_client_of(Arc::new(PASSES_ERRORS_ON), OutsideCustody::ManagedRefusal)
                .await;
        let lease = fixture
            .client
            .owner_approval_bindings()
            .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
            .expect("lease");
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0", "id": 22, "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "sessionId": SESSION,
                    "message": "m".repeat(QUESTION_OFFER_MAX_BYTES + 128),
                    "requestedSchema": {"type": "object", "properties": {"note": {"type": "string"}}}
                }
            }))
            .await;
        assert_eq!(
            fixture.peer.read().await,
            json!({"jsonrpc":"2.0","id":22,"result":{"action":"cancel"}})
        );
        let ended = fixture.unanswered_asks.ended();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].kind, UnansweredAskKind::Question);
        assert!(matches!(
            ended[0].reason,
            NoAnswerReason::TooLarge { bytes } if bytes > QUESTION_OFFER_MAX_BYTES
        ));
        drop(lease);
        fixture.client.shutdown().await;
    }

    // Oversized Cursor question (> QUESTION_OFFER_MAX_BYTES).
    {
        let cursor = NoAnswerCarrierBehavior {
            permission: NoAnswerCarrier::Cancelled,
            question: NoAnswerCarrier::CancelledThenMessage,
        };
        let mut fixture =
            setup_connected_client_of(Arc::new(cursor), OutsideCustody::ManagedRefusal).await;
        let lease = fixture
            .client
            .owner_approval_bindings()
            .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
            .expect("lease");
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0", "method": "session/update", "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call", "toolCallId": "tool-q-big", "title": "Ask",
                        "kind": "other", "status": "pending"
                    }
                }
            }))
            .await;
        fixture.peer.sync().await;
        fixture
            .peer
            .send(json!({
                "jsonrpc": "2.0", "id": 23, "method": "cursor/ask_question", "params": {
                    "toolCallId": "tool-q-big",
                    "title": "q".repeat(QUESTION_OFFER_MAX_BYTES + 128),
                    "questions": [{
                        "id": "q1", "prompt": "Pick one",
                        "options": [{"id": "opt-a", "label": "A"}], "allowMultiple": false
                    }]
                }
            }))
            .await;
        assert_eq!(fixture.peer.read().await, cancelled(23));
        let ended = fixture.unanswered_asks.ended();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].kind, UnansweredAskKind::Question);
        assert!(matches!(
            ended[0].reason,
            NoAnswerReason::TooLarge { bytes } if bytes > QUESTION_OFFER_MAX_BYTES
        ));
        drop(lease);
        fixture.client.shutdown().await;
    }
}
