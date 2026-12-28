//! R62 and B1 through the composed Host, against a scripted agent that holds its turn's output
//! until the case signals it: a placed prompt reads "placed" until the agent's own output on
//! its turn, then "seen at the agent"; and the agent's echo of a live prompt never gives the
//! user message a second place, in the hub or in the log.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A case whose stores cannot be read, or an unexpected status answer, must fail."
)]

use std::path::Path;

use serde_json::{Value, json};
use session_event_model::ItemFamily;
use switchboard_session_calls::{
    ReadContractVersion, RequestStanding, RequestStatusOutcome, RequestStatusRequest,
    RequestStatusResponse,
};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{CommandReceiptState, Item};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;
use workspace_ids::RequestId;

use super::commands::{address, auto, local_owner, person, start, started};
use super::rig::{FixtureAgent, Rig, RigSession, user_text};

const PROMPT: &str = "answer once you are let";
const ANSWER: &str = "here is the answer";

/// What a held-output agent does besides its one held turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HeldScript {
    OnePrompt,
    /// It records its prompts and answers two more at once.
    Queue,
    /// As `Queue`, and it first reads a stop of the held turn, which it then ends normally.
    QueueAfterStop,
}

/// The scripted agent behind [`FixtureAgent::HeldOutput`]: it answers `initialize` and
/// `session/new`, reads one `session/prompt`, echoes `echo_prompt` back if named, waits for a
/// signal on `signal`, then sends its answer and ends the turn.
pub(super) fn held_output_agent(
    signal: &Path,
    echo_prompt: Option<&str>,
    script: HeldScript,
) -> codex_router_host::ExternalProviderLaunch {
    let update = |kind: &str, text: &str| -> Value {
        json!({"action": "send", "message": {
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "fixture-session", "update": {
                "sessionUpdate": kind,
                "content": {"type": "text", "text": text},
            }},
        }})
    };
    let prompt = || {
        let mut step = json!({"action":"expect_request","requestName":"prompt","method":"session/prompt","params":{}});
        if script != HeldScript::OnePrompt {
            step.as_object_mut().expect("prompt step").insert(
                "recordPath".into(),
                json!(signal.with_file_name("prompts.jsonl")),
            );
        }
        step
    };
    let mut steps = vec![
        json!({"action": "expect_request", "requestName": "initialize", "method": "initialize", "params": {}}),
        json!({"action": "respond", "requestName": "initialize", "result": {
            "protocolVersion": 1,
            "agentCapabilities": {},
            "agentInfo": {"name": "held-output-fixture", "version": "1"},
        }}),
        json!({"action": "expect_request", "requestName": "new", "method": "session/new", "params": {}}),
        json!({"action": "respond", "requestName": "new", "result": {"sessionId": "fixture-session"}}),
        prompt(),
    ];
    if let Some(echo) = echo_prompt {
        steps.push(update("user_message_chunk", echo));
    }
    if script == HeldScript::QueueAfterStop {
        steps.push(json!({"action":"expect_message","message":{"method":"session/cancel"}}));
    }
    steps.extend([
        json!({"action": "wait_for_socket_signal", "socketPath": signal}),
        update("agent_message_chunk", ANSWER),
        json!({"action": "respond", "requestName": "prompt", "result": {"stopReason": "end_turn"}}),
    ]);
    if script != HeldScript::OnePrompt {
        for _ in 0..2 {
            steps.push(prompt());
            steps.push(json!({"action":"respond","requestName":"prompt","result":{"stopReason":"end_turn"}}));
        }
    }
    scripted_launch(steps, signal)
}

/// The scripted agent behind [`FixtureAgent::AskOpen`]: it takes one prompt, refuses the next
/// as agy 1.6.4 does while one of its asks is open, then ends its turn on `signal`.
pub(super) fn ask_open_agent(signal: &Path) -> codex_router_host::ExternalProviderLaunch {
    scripted_launch(
        vec![
            json!({"action": "expect_request", "requestName": "initialize", "method": "initialize", "params": {}}),
            json!({"action": "respond", "requestName": "initialize", "result": {
                "protocolVersion": 1,
                "agentCapabilities": {},
                "agentInfo": {"name": "ask-open-fixture", "version": "1"},
            }}),
            json!({"action": "expect_request", "requestName": "new", "method": "session/new", "params": {}}),
            json!({"action": "respond", "requestName": "new", "result": {"sessionId": "fixture-session"}}),
            json!({"action": "expect_request", "requestName": "prompt", "method": "session/prompt", "params": {}}),
            json!({"action": "expect_request", "requestName": "steer", "method": "session/prompt", "params": {}}),
            json!({"action": "respond_error", "requestName": "steer", "code": -32603, "message":
                "Can't add this prompt to session fixture-session: the running prompt is waiting \
                 for a permission or question answer; answer it or send session/cancel, then send \
                 this prompt again"}),
            json!({"action": "wait_for_socket_signal", "socketPath": signal}),
            json!({"action": "respond", "requestName": "prompt", "result": {"stopReason": "end_turn"}}),
        ],
        signal,
    )
}

fn scripted_launch(steps: Vec<Value>, signal: &Path) -> codex_router_host::ExternalProviderLaunch {
    let mut launch = crate::provider_fixture_launch::launch(
        "scripted-acp-agent.ts",
        vec![Value::Array(steps).to_string()],
    );
    launch.environment.push((
        "ACP_FIXTURE_DIAGNOSTICS".to_owned(),
        signal
            .with_file_name("fixture-diagnostics.log")
            .display()
            .to_string(),
    ));
    launch
}

impl Rig {
    /// The receipt state the log keeps for `request_id`.
    async fn receipt_state(
        &self,
        session: &RigSession,
        request_id: &RequestId,
    ) -> CommandReceiptState {
        self.writer
            .receipt(&session.key, request_id.as_str())
            .await
            .expect("receipt read")
            .expect("the request is on record")
            .state
    }

    /// Yields until the log reads `request_id` as seen at the agent.
    async fn until_seen_at_agent(&self, session: &RigSession, request_id: &RequestId) {
        while self.receipt_state(session, request_id).await != CommandReceiptState::SeenAtAgent {
            tokio::task::yield_now().await;
        }
    }

    /// How many "seen at the agent" events the log holds for `request_id`.
    async fn seen_at_agent_events(&self, session: &RigSession, request_id: &RequestId) -> usize {
        self.writer
            .request_events(&session.key, request_id.as_str())
            .await
            .expect("request events")
            .iter()
            .filter(|event| {
                matches!(
                    event.record.payload,
                    SessionLogEventPayload::Command {
                        command: CommandEvent::SeenAtAgent
                    }
                )
            })
            .count()
    }

    /// What the command owner answers `principal` asking what happened to `request_id` on the
    /// `index`th session: a status question, which sends nothing to the agent.
    async fn what_happened(
        &self,
        principal: &VerifiedReadPrincipal,
        index: usize,
        request_id: &RequestId,
    ) -> RequestStanding {
        let response = self
            .service
            .query_request_status(
                principal,
                RequestStatusRequest {
                    address: address(index),
                    read_version: ReadContractVersion::SERVED,
                    request_id: request_id.clone(),
                },
            )
            .await;
        match response {
            RequestStatusResponse::Answered {
                outcome: RequestStatusOutcome::OnRecord { standing, .. },
                ..
            } => standing,
            other => panic!("expected the request on record, got {other:?}"),
        }
    }

    /// Every finished user message the session's whole log holds, whoever saved it.
    async fn every_logged_user_item(&self, session: &RigSession) -> Vec<(String, Item)> {
        self.writer
            .durable_cut(&session.key, 0)
            .await
            .expect("durable cut")
            .expect("the session has a log")
            .events
            .into_iter()
            .filter_map(|event| match event.record.payload {
                SessionLogEventPayload::ItemFinished { item } if user_text(&item).is_some() => {
                    Some((event.record.request_id, item))
                }
                _ => None,
            })
            .collect()
    }
}

/// Oracle: R62 — "seen at the agent" is the agent's own first output on the prompt's turn,
/// never the placement. While the agent holds its output the prompt reads `Placed`; once it
/// outputs, it reads `SeenAtAgent`, recorded once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_placed_prompt_is_seen_at_the_agent_only_once_the_agent_outputs() {
    // Arrange
    let rig = start(FixtureAgent::HeldOutput { echo_prompt: None }, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let signal = UnixListener::bind(rig.output_signal_path()).expect("output signal");

    // Act: the prompt is placed while the agent holds its output.
    let (request, ending) = rig.send(&owner, 1, auto(PROMPT)).await;
    let (turn, item_id) = started(&ending);
    let (mut held, _) = signal.accept().await.expect("the agent waits to output");
    let logged = rig.until_user_item_logged(&session, &request).await;
    let typed = rig.typed_user_items(&session).await;
    while !rig.writer.is_idle() {
        tokio::task::yield_now().await;
    }
    let before_output = rig.receipt_state(&session, &request).await;
    // Act: the agent outputs and ends its turn.
    held.write_all(b"output").await.expect("signal the agent");
    rig.until_seen_at_agent(&session, &request).await;
    rig.until_turn_end_logged(&session, &turn).await;
    let after_turn = rig.receipt_state(&session, &request).await;
    let seen_events = rig.seen_at_agent_events(&session, &request).await;
    rig.shutdown().await;

    // Assert: placed, and only placed, until the agent's own output.
    let [placed] = logged.as_slice() else {
        panic!("one saved user message: {logged:?}");
    };
    assert_eq!(placed.id, item_id);
    assert_eq!(
        typed.iter().map(|item| &item.id).collect::<Vec<_>>(),
        [&item_id]
    );
    assert_eq!(
        before_output,
        CommandReceiptState::Placed,
        "placement alone is not seen at the agent"
    );
    // Assert: the agent's output moved it to seen, once.
    assert_eq!(after_turn, CommandReceiptState::SeenAtAgent);
    assert_eq!(seen_events, 1, "seen at the agent is recorded once");
}

/// Oracle: R62 across a restart of the command owner — a prompt placed before the owner
/// restarts reads `Placed` until the agent's own output after the restart, then `SeenAtAgent`,
/// recorded once. Nothing is sent to the restarted owner but a status question about the
/// prompt: no prompt, steer, interrupt, fork or dispatch starts its watch of the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_placed_before_the_command_owner_restarts_is_seen_at_the_agents_later_output() {
    // Arrange: the prompt is placed while the agent holds its output.
    let mut rig = start(FixtureAgent::HeldOutput { echo_prompt: None }, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let signal = UnixListener::bind(rig.output_signal_path()).expect("output signal");
    let (request, ending) = rig.send(&owner, 1, auto(PROMPT)).await;
    let (turn, _) = started(&ending);
    let (mut held, _) = signal.accept().await.expect("the agent waits to output");
    rig.until_user_item_logged(&session, &request).await;
    while !rig.writer.is_idle() {
        tokio::task::yield_now().await;
    }
    let before_restart = rig.receipt_state(&session, &request).await;

    // Act: the command owner restarts over the same log, hub and agent; nothing is sent to it.
    rig.restart_command_owner().await;
    let after_restart = rig.what_happened(&owner, 1, &request).await;
    // Act: the agent outputs and ends its turn; only the status question follows.
    held.write_all(b"output").await.expect("signal the agent");
    rig.until_turn_end_logged(&session, &turn).await;
    rig.until_seen_at_agent(&session, &request).await;
    let after_output = rig.what_happened(&owner, 1, &request).await;
    let seen_events = rig.seen_at_agent_events(&session, &request).await;
    rig.shutdown().await;

    // Assert
    assert_eq!(before_restart, CommandReceiptState::Placed);
    assert_eq!(
        after_restart,
        RequestStanding::Placed,
        "the restart itself is not an answer"
    );
    assert_eq!(after_output, RequestStanding::SeenAtAgent);
    assert_eq!(seen_events, 1, "seen at the agent is recorded once");
}

/// Oracle: B1 — the agent echoes a live prompt back as its own user message. The hub keeps
/// one user item, the Router's, with the echo bound to it, and the log saves that one user
/// message, under the prompt's request, and no other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_echo_of_a_live_prompt_leaves_one_user_message() {
    // Arrange
    let rig = start(
        FixtureAgent::HeldOutput {
            echo_prompt: Some(PROMPT),
        },
        1,
    )
    .await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let signal = UnixListener::bind(rig.output_signal_path()).expect("output signal");

    // Act: the agent echoes the prompt, then outputs once signalled; its output follows the
    // echo through the hub, so once the prompt is seen at the agent the echo was taken in.
    let (request, ending) = rig.send(&owner, 1, auto(PROMPT)).await;
    let (turn, item_id) = started(&ending);
    let (mut held, _) = signal.accept().await.expect("the agent waits to output");
    held.write_all(b"output").await.expect("signal the agent");
    rig.until_seen_at_agent(&session, &request).await;
    rig.until_turn_end_logged(&session, &turn).await;
    let typed = rig.typed_user_items(&session).await;
    let echo_bound_to = rig
        .hub
        .typed_item_correlation_live(&session.board, &item_id)
        .await
        .expect("typed items");
    let logged = rig.every_logged_user_item(&session).await;
    rig.shutdown().await;

    // Assert: one user item in the hub, the Router's, and the agent's echo is bound to it.
    let [user] = typed.as_slice() else {
        panic!("one user message in the hub's typed view: {typed:?}");
    };
    assert_eq!((&user.id, user_text(user)), (&item_id, Some(PROMPT)));
    assert_eq!(
        echo_bound_to.map(|correlation| correlation.family),
        Some(ItemFamily::UserMessage),
        "the agent's echo was taken in and bound to the Router's item"
    );
    // Assert: one user message in the whole log, saved under the prompt's request.
    let [(logged_request, logged_item)] = logged.as_slice() else {
        panic!("one user message in the session log: {logged:?}");
    };
    assert_eq!(logged_request, request.as_str());
    assert_eq!(
        (&logged_item.id, logged_item.order),
        (&user.id, user.order),
        "saved at the hub's one place"
    );
}
