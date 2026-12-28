//! A prompt the agent answers by starting a new turn (T-0170): the caller is told which turn runs,
//! never that it completed, and that turn's progress and reply are on `events_observe` under the
//! same turn ID. The agent, its delays and its idle signal are scripted; the Host, its API and the
//! clients are real.

#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "A Host or fixture that cannot start or answer must fail its test."
)]

use crate::provider_send_behaviour::{ComposedHost, SHORT_WAIT};
use codex_router_host::ExternalProviderLaunchBinding;
use collaboration_client::{
    CollaborationAccess, CollaborationClient, ConversationActor, ConversationClient,
    ConversationPromptInput,
};
use collaboration_protocol::{
    ApiSocketPath, BoundedObservationRequest, MessageDelivery, ObservationEventNotification,
    OperationId, ProviderIdentity, SessionRef,
};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde_json::{Value, json};
use session_event_model::{SessionEvent, SessionItemKind};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long the steer's caller may wait; it is answered as soon as the agent answers the steer.
const STEER_WAIT_SECONDS: u64 = 10;

/// Reads one session's hub events as `events_observe` streams them.
struct ObservedEvents {
    events: tokio::sync::mpsc::UnboundedReceiver<ObservationEventNotification>,
    call: tokio::task::JoinHandle<()>,
    seen: Vec<(u64, SessionEvent)>,
}

impl ObservedEvents {
    fn follow(client: &CollaborationClient, target: &SessionRef) -> Self {
        let client = client.clone();
        let request = BoundedObservationRequest {
            target: target.clone(),
            timeout_seconds: 60,
            max_events: 256,
            max_bytes: 1_048_576,
            after_sequence: None,
            epoch: None,
            service_epoch: None,
        };
        let (observed, events) = tokio::sync::mpsc::unbounded_channel();
        let call = tokio::spawn(async move {
            let _ended = client
                .observe_provider_session_streaming(request, Some(observed))
                .await;
        });
        Self {
            events,
            call,
            seen: Vec::new(),
        }
    }

    /// Reads on until `wanted` arrives; the test runner bounds the case.
    async fn until(&mut self, wanted: impl Fn(&SessionEvent) -> bool) {
        loop {
            let Some(notification) = self.events.recv().await else {
                panic!("the observation ended early; observed {:?}", self.seen);
            };
            // The marker that ends the retained history is not a session event.
            let Some(event) = notification.event.get("event") else {
                continue;
            };
            let sequence = notification.event["sequence"]
                .as_u64()
                .expect("every hub event has its sequence");
            let event: SessionEvent =
                serde_json::from_value(event.clone()).expect("a session event");
            let found = wanted(&event);
            self.seen.push((sequence, event));
            if found {
                return;
            }
        }
    }
}

impl Drop for ObservedEvents {
    fn drop(&mut self) {
        self.call.abort();
    }
}

fn agent_text(event: &SessionEvent, text: &str) -> bool {
    matches!(event, SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item }
        if item.kind == SessionItemKind::AgentMessage && item.text.as_deref() == Some(text))
}

/// The two callers an agent has: the typed client the CLI uses, and the MCP tool.
#[derive(Clone, Copy, Debug)]
enum Caller {
    Client,
    McpTool,
}

/// What the caller read: the structured answer, and the words beside it.
struct Told {
    answer: Value,
    words: Option<String>,
}

async fn prompt(
    host: &ComposedHost,
    caller: Caller,
    target: &SessionRef,
    owner: &ProviderIdentity,
    text: &str,
    wait: Duration,
) -> Told {
    let input = ConversationPromptInput {
        delivery: MessageDelivery::Auto,
        operation_id: Some(OperationId::generate()),
        target: target.clone(),
        working_directory: None,
        requested_by: ConversationActor::Typed(owner.to_board_identity().expect("actor")),
        approver: Some(owner.clone()),
        message: serde_json::from_value(json!({"kind":"humanUser","text":text}))
            .expect("prompt content"),
        effort: None,
        generation: None,
    };
    match caller {
        Caller::Client => {
            let result = ConversationClient::connect(
                &CollaborationAccess::api(host.client.directory()),
                &target.endpoint,
            )
            .await
            .expect("conversation client")
            .prompt(input, wait, CancellationToken::new())
            .await
            .expect("the prompt is answered, not refused");
            Told {
                words: result.started_turn_receipt(),
                answer: serde_json::to_value(result).expect("client answer"),
            }
        }
        Caller::McpTool => {
            let mut arguments = serde_json::to_value(input).expect("tool arguments");
            arguments["timeoutSeconds"] = json!(wait.as_secs());
            call_prompt_tool(host, arguments).await
        }
    }
}

/// Calls the MCP tool itself, as an agent's own MCP client does, and reads both of its blocks.
async fn call_prompt_tool(host: &ComposedHost, arguments: Value) -> Told {
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let http = reqwest::Client::builder()
        .unix_socket(
            host.root
                .path()
                .join(ApiSocketPath::ServiceSocket.file_name()),
        )
        .no_proxy()
        .build()
        .expect("HTTP client");
    let body = http
        .post("http://localhost/mcp/session")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"conversation_prompt","arguments":arguments}}))
        .send()
        .await
        .expect("MCP response")
        .text()
        .await
        .expect("MCP body");
    let frame = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .rfind(|line| !line.is_empty())
        .unwrap_or(&body);
    let reply: Value = serde_json::from_str(frame).expect("MCP frame");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let content = reply["result"]["content"].as_array().expect("content");
    Told {
        answer: reply["result"]["structuredContent"].clone(),
        words: content
            .get(1)
            .and_then(|block| block["text"].as_str())
            .map(str::to_owned),
    }
}

/// Oracle: DESIGN-AND-PLAN §2.3: a steer that started a turn answers `providerSteerStartedTurn`
/// with the turn ID (never a completed prompt, never an error), and `turnStarted`, the reply and
/// `turnEnded` of that turn follow in sequence on `events_observe`.
async fn steer_that_starts_a_turn_is_told_and_observable(caller: Caller) {
    // Arrange: the first turn has shown its text and is held.
    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("wire.jsonl");
    let binding = ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("provider-steering-agent.ts")
                .to_string_lossy()
                .into_owned(),
            "started".to_owned(),
            receipt.display().to_string(),
        ],
    )
    .expect("Claude binding");
    let host = ComposedHost::start(binding, "claude-local").await;
    let owner = ComposedHost::human("started-turn-owner");
    let target = host.create(&owner).await;
    let mut observed = ObservedEvents::follow(&host.client, &target);
    let held = prompt(&host, Caller::Client, &target, &owner, "first", SHORT_WAIT).await;
    observed
        .until(|event| agent_text(event, "old response"))
        .await;

    // Act: the steer is answered while its turn still runs, then the agent replies and goes idle.
    let told = prompt(
        &host,
        caller,
        &target,
        &owner,
        "second",
        Duration::from_secs(STEER_WAIT_SECONDS),
    )
    .await;
    let detail = &told.answer["settlement"]["detail"];
    let Some(turn) = detail["turnId"].as_str().map(str::to_owned) else {
        panic!("the answer names no started turn: {}", told.answer);
    };
    observed
        .until(
            |event| matches!(event, SessionEvent::TurnStarted { turn_id, .. } if *turn_id == turn),
        )
        .await;
    let ended_when_told = observed.seen.iter().any(
        |(_, event)| matches!(event, SessionEvent::TurnEnded { turn_id, .. } if *turn_id == turn),
    );
    for release in [".release-old", ".release-idle"] {
        node_test_fixture::release_fixture(&receipt, release).expect("release the agent");
    }
    observed
        .until(|event| matches!(event, SessionEvent::TurnEnded { turn_id, .. } if *turn_id == turn))
        .await;
    host.runtime.shutdown().await.expect("Host shutdown");

    // Assert: the answer names the running turn and nothing more.
    assert_eq!(held.answer["kind"], "pending", "{}", held.answer);
    assert_eq!(told.answer["kind"], "completed", "{}", told.answer);
    assert_eq!(
        detail,
        &json!({"kind":"providerSteerStartedTurn","turnId":turn})
    );
    assert!(
        told.answer["settlement"]["stopReason"].is_null(),
        "a running turn has no stop reason: {}",
        told.answer
    );
    assert_eq!(
        told.words,
        Some(format!(
            "Steer started a new turn ({turn}); the agent is still running. Read its progress and reply with events_observe (items between turnStarted and turnEnded for this turnId)."
        ))
    );
    assert!(!ended_when_told, "the turn was still running when told");

    // Assert: the turn's start, reply and end arrive in sequence order.
    let position = |wanted: &dyn Fn(&SessionEvent) -> bool| {
        observed
            .seen
            .iter()
            .find(|(_, event)| wanted(event))
            .map(|(sequence, _)| *sequence)
            .unwrap_or_else(|| panic!("missing from {:?}", observed.seen))
    };
    let started = position(
        &|event| matches!(event, SessionEvent::TurnStarted { turn_id, .. } if *turn_id == turn),
    );
    let replied = position(&|event| agent_text(event, "new response"));
    let ended = position(
        &|event| matches!(event, SessionEvent::TurnEnded { turn_id, .. } if *turn_id == turn),
    );
    assert!(
        started < replied && replied < ended,
        "started {started}, replied {replied}, ended {ended}"
    );
    assert!(
        observed
            .seen
            .is_sorted_by(|(earlier, _), (later, _)| earlier < later),
        "events arrive in sequence order: {:?}",
        observed.seen
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_is_told_of_the_turn_its_steer_started() {
    steer_that_starts_a_turn_is_told_and_observable(Caller::Client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mcp_tool_tells_of_the_turn_its_steer_started() {
    steer_that_starts_a_turn_is_told_and_observable(Caller::McpTool).await;
}
