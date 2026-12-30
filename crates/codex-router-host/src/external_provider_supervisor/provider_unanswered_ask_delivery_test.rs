#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! T-0185 on the wire of the real owner: when a session is told that nobody
//! refused its ask, and when it is not.

use std::{path::Path, sync::Arc};

use acp_client_runtime::{
    UnansweredAskKind,
    approval_bridge::{AskingRun, NoAnswerReason, UnansweredAsk, UnansweredAskSink as _},
};
use approval_request_protocol::{HolderEnding, ProviderCancellation, QuestionAnswer};
use collaboration_protocol::OperationId;
use provider_session_machines::{
    session_turn_machine::SessionTurn, unanswered_ask_queue::AttemptEnding,
};
use serde_json::json;
use switchboard_approval_ports::{
    LocalApprovalRefusal, MacWaitCause, ProviderAskEnding, ReplyKind, ReplyableStopCause,
};

use super::super::asking_agent_fixture::{
    AGY_ASK_OPEN, AskingAgent, SESSION, agy, answered, cancelled, denied, is_idle, permission,
    prompt, timed_out, working_agent,
};
use super::UnansweredAskDelivery;
use crate::provider_test_support::AcpFixtureScript;

fn correction_of(titled: &str, did_not_run: &str) -> String {
    format!(
        "[Switchboard] Correction to the last tool result: nobody refused it. The {titled} timed \
         out after 1 hour without an answer.{did_not_run} You may ask again if you still need it."
    )
}

#[tokio::test]
async fn an_agy_session_is_told_in_its_running_turn_right_behind_the_answer() {
    // Arrange
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(cancelled(801))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of(
                        "approval request \"Run tests\"",
                        " It did not run.",
                    )),
                )
                .write_marker(&root.join("told"))
                .respond("work", json!({"stopReason": "end_turn"}))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;
    let working = agent.snapshots.borrow().turn;

    // Act
    agent.answer(&waits[0], timed_out());
    agent.until(is_idle).await;

    // Assert: one turn carried the work and the correction.
    let SessionTurn::Running { turn } = working else {
        panic!("the ask came out of a running turn: {working:?}");
    };
    let ended = agent.snapshots.borrow().last_live_turn.clone().unwrap();
    assert_eq!(ended.turn, turn);
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn an_idle_session_is_told_in_a_new_turn() {
    // Arrange: a question that outlives the turn it was asked in.
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(json!({
                    "jsonrpc": "2.0", "id": 801, "method": "elicitation/create",
                    "params": {
                        "mode": "form", "sessionId": SESSION, "message": "Which branch?",
                        "requestedSchema": {
                            "type": "object", "properties": {"note": {"type": "string"}}
                        }
                    }
                }))
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_message(json!({
                    "jsonrpc": "2.0", "id": 801, "result": {"action": "cancel"}
                }))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of("question \"Which branch?\"", "")),
                )
                .write_marker(&root.join("told"))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;
    agent.until(is_idle).await;
    let first = agent.snapshots.borrow().last_live_turn.clone().unwrap();

    // Act
    agent.answer(
        &waits[0],
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::<QuestionAnswer, ProviderCancellation>::TimedOut {},
        }),
    );

    // Assert: a second turn ended.
    agent
        .until(|snapshot| {
            is_idle(snapshot)
                && snapshot
                    .last_live_turn
                    .as_ref()
                    .is_some_and(|ended| ended.turn != first.turn)
        })
        .await;
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn a_correction_waits_until_no_other_ask_is_open() {
    // Arrange: agy refuses a message while an ask is open, so its script takes
    // the second ask's answer before the message.
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(permission(801, "Run tests"))
                .send(permission(802, "Push"))
                .expect_message(cancelled(801))
                .expect_message(answered(
                    802,
                    json!({"outcome": "selected", "optionId": "deny"}),
                ))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of(
                        "approval request \"Run tests\"",
                        " It did not run.",
                    )),
                )
                .write_marker(&root.join("told"))
                .respond("work", json!({"stopReason": "end_turn"}))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(2).await;

    // Act
    agent.answer(&waits[0], timed_out());
    agent.let_an_early_message_through().await;
    agent.answer(&waits[1], denied());
    agent.until(is_idle).await;

    // Assert
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn a_refused_correction_is_kept_and_told_after_the_turn() {
    // Arrange: agy opened another ask, not yet reported, as the message came.
    let text = correction_of("approval request \"Run tests\"", " It did not run.");
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(cancelled(801))
                .expect_request("refused", "session/prompt", prompt(&text))
                .respond_error_saying("refused", -32603, AGY_ASK_OPEN)
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_request("correction", "session/prompt", prompt(&text))
                .write_marker(&root.join("told"))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;
    let SessionTurn::Running { turn: working } = agent.snapshots.borrow().turn else {
        panic!("the ask came out of a running turn");
    };

    // Act
    agent.answer(&waits[0], timed_out());

    // Assert: a second turn carried it.
    agent
        .until(|snapshot| {
            is_idle(snapshot)
                && snapshot
                    .last_live_turn
                    .as_ref()
                    .is_some_and(|ended| ended.turn != working)
        })
        .await;
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

/// The agent's script after an ask that needs no correction: a message would
/// leave the marker `told`.
fn ends_untold(script: AcpFixtureScript, root: &Path, stop_reason: &str) -> AcpFixtureScript {
    script
        .respond("work", json!({"stopReason": stop_reason}))
        .expect_terminal_request("unwanted", "session/prompt", json!({"sessionId": SESSION}))
        .write_marker(&root.join("told"))
}

#[tokio::test]
async fn a_person_who_denies_leaves_the_programs_own_words() {
    // Arrange
    let mut agent = AskingAgent::start(
        |root| {
            let script = working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(answered(
                    801,
                    json!({"outcome": "selected", "optionId": "deny"}),
                ));
            ends_untold(script, root, "end_turn")
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;

    // Act
    agent.answer(&waits[0], denied());
    agent.until(is_idle).await;
    agent.let_an_early_message_through().await;

    // Assert
    let root = agent.finish().await;
    assert!(!root.path().join("told").exists());
}

#[tokio::test]
async fn a_stopped_turn_is_answered_cancelled_and_told_nothing() {
    // Arrange
    let mut agent = AskingAgent::start(
        |root| {
            let script = working_agent()
                .send(permission(801, "Run tests"))
                .expect_messages_unordered(vec![
                    json!({
                        "jsonrpc": "2.0", "method": "session/cancel",
                        "params": {"sessionId": SESSION}
                    }),
                    cancelled(801),
                ]);
            ends_untold(script, root, "cancelled")
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;

    // Act: the owner cancels the turn, and custody answers its ask as stopped.
    let ((), ()) = tokio::join!(agent.cancel_the_work(), async {
        let stopped = agent
            .custody
            .wait_ended_event(MacWaitCause::TurnStopRequested)
            .await;
        assert_eq!(stopped, waits[0]);
        agent.answer(
            &stopped,
            ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
                ReplyableStopCause::TurnStopped,
            )),
        );
    });
    agent.until(is_idle).await;
    agent.let_an_early_message_through().await;

    // Assert
    let root = agent.finish().await;
    assert!(!root.path().join("told").exists());
}

#[tokio::test]
async fn an_error_carrying_the_reason_needs_no_followup_message() {
    // Arrange
    let carrier = acp_client_runtime::test_behavior::NoAnswerCarrierBehavior {
        permission: acp_client_runtime::NoAnswerCarrier::ErrorCarriesReason,
        question: acp_client_runtime::NoAnswerCarrier::CancelledThenMessage,
    };
    let mut agent = AskingAgent::start(
        |root| {
            let script = working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(json!({
                    "jsonrpc": "2.0", "id": 801,
                    "error": {"code": -32000, "message": "No answer: this approval request timed \
                        out after 1 hour. Nobody refused it. It did not run. You may ask again if \
                        you still need it."}
                }));
            ends_untold(script, root, "end_turn")
        },
        Arc::new(carrier),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;

    // Act
    agent.answer(&waits[0], timed_out());
    agent.until(is_idle).await;
    agent.let_an_early_message_through().await;

    // Assert
    let root = agent.finish().await;
    assert!(!root.path().join("told").exists());
}

#[tokio::test]
async fn an_idle_session_still_held_by_its_last_send_is_told_once_that_is_over() {
    // Arrange: the turn is over, and a send of the session still holds it.
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of(
                        "approval request \"Run tests\"",
                        " It did not run.",
                    )),
                )
                .write_marker(&root.join("told"))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    agent.until(is_idle).await;
    agent
        .supervisor
        .wait_until_no_send_holds(&agent.target)
        .await;
    let held = agent
        .supervisor
        .hold_pending_dispatch_for_test(&agent.target, OperationId::generate());
    let first = agent.snapshots.borrow().last_live_turn.clone().unwrap();
    let delivery = UnansweredAskDelivery::of(Arc::downgrade(&agent.supervisor));
    let mut settled = delivery.0.settled.subscribe();

    // Act: the idle try is refused, and only then the hold goes.
    let run = AskingRun {
        provider_session_id: SESSION.to_owned(),
        incarnation: agent.snapshots.borrow().owner.incarnation,
        generation: first.generation,
    };
    delivery.ask_ended_without_answer(
        run,
        UnansweredAsk {
            kind: UnansweredAskKind::Permission,
            title: "Run tests".to_owned(),
            reason: NoAnswerReason::TimedOut,
        },
    );
    let refused = settled
        .wait_for(|settled| !settled.is_empty())
        .await
        .unwrap()
        .clone();
    agent.let_an_early_message_through().await;
    assert_eq!(
        settled.borrow().len(),
        1,
        "it does not ask again while held"
    );
    assert_eq!(refused, [AttemptEnding::HeldByEarlierSend]);
    drop(held);

    // Assert: a second turn carried it.
    agent
        .until(|snapshot| {
            is_idle(snapshot)
                && snapshot
                    .last_live_turn
                    .as_ref()
                    .is_some_and(|ended| ended.turn != first.turn)
        })
        .await;
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn cursor_real_carriers_send_correction_for_unshowable_permission_and_question() {
    // Finding 1 with Cursor's real production CursorAcpBehavior: an unshowable permission
    // (empty options) and an unshowable Cursor question both receive cancelled + the follow-up
    // correction message naming the true reason, without cancelling the turn.
    let expected_perm_msg = "[Switchboard] Correction to the last tool result: nobody refused it. \
         The approval request \"Empty perm\" has no options, so nobody was asked. It did not run. \
         Ask in another way.";
    let expected_q_msg = "[Switchboard] Correction to the last tool result: nobody refused it. \
         The question \"Empty cursor ask\" has no options, so nobody was asked. Ask in another \
         way.";
    let marker_path = Arc::new(std::sync::OnceLock::new());
    let marker_for_script = Arc::clone(&marker_path);
    let mut agent = AskingAgent::start(
        |root| {
            let marker = root.join("told_both");
            let _ = marker_for_script.set(marker.clone());
            AcpFixtureScript::new()
                .expect_request("init", "initialize", json!({"protocolVersion": 1}))
                .respond(
                    "init",
                    json!({
                        "protocolVersion": 1,
                        "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                        "agentInfo": {"name": "cursor-asking-agent", "version": "1"},
                        "authMethods": [{"id": "cursor_login", "name": "Cursor Login"}]
                    }),
                )
                .expect_request("auth", "authenticate", json!({"methodId": "cursor_login"}))
                .respond("auth", json!({}))
                .expect_request("models", "cursor/list_available_models", json!({}))
                .respond("models", json!({"models": []}))
                .expect_request("load", "session/load", json!({"sessionId": SESSION}))
                .respond("load", json!({}))
                .expect_request("work", "session/prompt", prompt("do the work"))
                .send(json!({
                    "jsonrpc": "2.0",
                    "id": 901,
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": SESSION,
                        "toolCall": {"toolCallId": "tc-901", "title": "Empty perm"},
                        "options": []
                    }
                }))
                .expect_message(cancelled(901))
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_request("perm_corr", "session/prompt", prompt(expected_perm_msg))
                .send(json!({
                    "jsonrpc": "2.0",
                    "id": 902,
                    "method": "cursor/ask_question",
                    "params": {
                        "toolCallId": "tc-902",
                        "title": "Empty cursor ask",
                        "questions": [{
                            "id": "q1",
                            "prompt": "Pick one",
                            "options": [],
                            "allowMultiple": false
                        }]
                    }
                }))
                .expect_message(json!({
                    "jsonrpc": "2.0",
                    "id": 902,
                    "result": {"outcome": {"outcome": "cancelled"}}
                }))
                .respond("perm_corr", json!({"stopReason": "end_turn"}))
                .expect_request("q_corr", "session/prompt", prompt(expected_q_msg))
                .write_marker(&marker)
                .respond("q_corr", json!({"stopReason": "end_turn"}))
        },
        Arc::new(acp_provider_adapters::CursorAcpBehavior),
    )
    .await;

    agent
        .until(|snapshot| is_idle(snapshot) && marker_path.get().is_some_and(|path| path.is_file()))
        .await;
    let root = agent.finish().await;
    assert!(root.path().join("told_both").is_file());
}

#[tokio::test]
async fn broken_rule_notes_split_across_follow_up_prompts_when_exceeding_budget() {
    // Finding 5: notes carrying a person's answer are never collapsed into `more`,
    // precede ordinary notes, and follow up in a second prompt when one prompt fills.
    let first_answer = UnansweredAsk {
        kind: UnansweredAskKind::Question,
        title: "Port 1".to_owned(),
        reason: NoAnswerReason::AnswerBreaksRule {
            detail: "The answer to \"Port\" was 99999. The form allows 1 to 65535.".to_owned(),
        },
    };
    let second_answer = UnansweredAsk {
        kind: UnansweredAskKind::Question,
        title: "Port 2".to_owned(),
        reason: NoAnswerReason::AnswerBreaksRule {
            detail: "The answer to \"Port\" was 70000. The form allows 1 to 65535.".to_owned(),
        },
    };
    let expected_first = acp_client_runtime::approval_bridge::correction_message(
        std::slice::from_ref(&first_answer),
        0,
    );
    let expected_second = acp_client_runtime::approval_bridge::correction_message(
        std::slice::from_ref(&second_answer),
        0,
    );

    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_request("first", "session/prompt", prompt(&expected_first))
                .respond("first", json!({"stopReason": "end_turn"}))
                .expect_request("second", "session/prompt", prompt(&expected_second))
                .write_marker(&root.join("told_two"))
                .respond("second", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    agent.until(is_idle).await;
    agent
        .supervisor
        .wait_until_no_send_holds(&agent.target)
        .await;
    let first_turn = agent.snapshots.borrow().last_live_turn.clone().unwrap();
    // Envelope is 512 bytes; 660 leaves room for one broken-rule entry (~120 bytes) per prompt.
    let delivery =
        UnansweredAskDelivery::with_max_batch_bytes(Arc::downgrade(&agent.supervisor), 660);
    let mut settled = delivery.0.settled.subscribe();
    let run = AskingRun {
        provider_session_id: SESSION.to_owned(),
        incarnation: agent.snapshots.borrow().owner.incarnation,
        generation: first_turn.generation,
    };
    delivery.ask_ended_without_answer(run.clone(), first_answer);
    delivery.ask_ended_without_answer(run, second_answer);

    settled
        .wait_for(|items| {
            items
                .iter()
                .filter(|ending| **ending == AttemptEnding::PerhapsTaken)
                .count()
                >= 2
        })
        .await
        .unwrap();
    agent.until(is_idle).await;
    let root = agent.finish().await;
    assert!(root.path().join("told_two").is_file());
}
