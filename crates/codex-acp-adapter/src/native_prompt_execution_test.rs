use super::attach_final_reply;
use crate::final_reply_selection::FinalReplySelection;
use crate::{NativeInterruptionState, NativePromptTerminal, PromptSettlement};
use serde_json::json;

fn accepted_prompt_settlement() -> PromptSettlement {
    let mut settlement = PromptSettlement::new(json!("prompt")).expect("prompt ID");
    settlement.mark_dispatched().expect("dispatch");
    settlement
        .accepted_turn("turn-a".to_owned())
        .expect("accepted turn");
    settlement
}

#[test]
fn unavailable_output_does_not_change_completion_and_cancel_keeps_interruption_metadata() {
    for (text, reason) in [
        ("x".repeat(1_048_577), "outputLimitExceeded"),
        ("before\u{0001}after".to_owned(), "outputInvalid"),
    ] {
        let mut selection = FinalReplySelection::new();
        selection.observe_completed_item(
            "thread-a",
            "turn-a",
            &json!({"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","phase":"final_answer","text":text}}}),
        );
        let mut settlement = accepted_prompt_settlement();
        let mut response = settlement
            .observe_terminal(Some("turn-a"), NativePromptTerminal::Completed)
            .expect("completed result");
        attach_final_reply(&mut response, selection.metadata());

        assert_eq!(response["result"]["stopReason"], "end_turn");
        assert_eq!(
            response["result"]["_meta"]["codex-router/finalReply"],
            json!({"kind":"unavailable","reason":reason})
        );
    }

    let mut selection = FinalReplySelection::new();
    selection.observe_completed_item(
        "thread-a",
        "turn-a",
        &json!({"method":"item/completed","params":{"threadId":"thread-a","turnId":"turn-a","item":{"type":"agentMessage","phase":"final_answer","text":"reply before cancellation"}}}),
    );
    let mut settlement = accepted_prompt_settlement();
    assert_eq!(settlement.request_cancel(), Some("turn-a"));
    let mut response = settlement
        .settle_cancel(NativeInterruptionState::Confirmed)
        .expect("cancelled result");
    attach_final_reply(&mut response, selection.metadata());

    assert_eq!(response["result"]["stopReason"], "cancelled");
    assert_eq!(
        response["result"]["_meta"]["codex-router/nativeInterruption"]["state"],
        "confirmed"
    );
    assert_eq!(
        response["result"]["_meta"]["codex-router/finalReply"],
        json!({"kind":"available","text":"reply before cancellation"})
    );

    let mut no_reply_settlement = accepted_prompt_settlement();
    assert_eq!(no_reply_settlement.request_cancel(), Some("turn-a"));
    let mut no_reply_response = no_reply_settlement
        .settle_cancel(NativeInterruptionState::Confirmed)
        .expect("cancelled before any reply item");
    attach_final_reply(
        &mut no_reply_response,
        FinalReplySelection::new().metadata(),
    );
    assert_eq!(
        no_reply_response["result"]["_meta"]["codex-router/finalReply"],
        json!({"kind":"available","text":null})
    );
}
