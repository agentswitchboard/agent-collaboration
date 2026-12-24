//! N6 to N7 tap: an agent permission request becomes an approval request for the
//! broker, and the broker's selected option becomes the ACP permission outcome.
//!
//! The agent is the scripted stdio fixture the other approval cases use; the
//! outcome record comes from the receipt the fixture writes when the agent
//! receives the client's answer.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::acp_owner_fixture::{FixtureClient, PolicyFixtureClient};
use acp_client_runtime::{
    AgentSessionClient, ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch,
    HistoryReplayFuture, InteractionFuture, InteractionPort, OwnerApprovalLease,
    ProviderPersistenceTarget, RefusedApprovalOffer, SessionEventSink,
    acp_transport::{CallbackKind, CallbackResolution},
};
use codex_router_test_support::node_taps::{
    CatalogRowExpectation, EdgeParty, MessageFamily, NodeStateSnapshot, ProtocolNode, RecordLayer,
    TapCase,
};
use provider_session_machines::{
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
};
use router_clock::ManualClock;
use serde_json::{Value, json};
use session_event_model::{
    ApprovalRequest, QuestionAnswerValue, QuestionRequest, QuestionResponse, SessionEvent,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use switchboard_harness_contracts::{
    ApprovalContext as ScopedApprovalContext, Decision, ExactTurn, RequestCancellation,
    RequestCancellationSignal, RequestFuture, RequestPolicy, StopRequestsCause, TransportRun,
    TurnMembership,
};
use tokio_util::sync::CancellationToken;

use crate::acp_owner_fixture::acp_wire_capture::{
    AgentSide, CapturedFrame, HELD_TURN_SETUP, frames_of, read_capture, record_frames,
};
use acp_client_runtime::approval_bridge_support::{deterministic_turn_id, open_wire_with_behavior};

const PERMISSION_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../acp-client-runtime/tests/support/permission-wire-agent.ts"
);
const BROKER: EdgeParty = EdgeParty::Node(ProtocolNode::N7ApprovalsBroker);
const AGENT: EdgeParty = EdgeParty::AcpAgent;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ApprovalContext {
    operation: u64,
    scope: Option<(SessionGeneration, TurnId)>,
}

#[derive(Default)]
struct BrokerStandIn {
    accepted: Mutex<Vec<ApprovalRequest>>,
    approval_contexts: Mutex<Vec<ApprovalContext>>,
    refused: Mutex<Option<RefusedApprovalOffer>>,
    /// Every decision the stand-in handed back, whole.
    decisions: Mutex<Vec<ApprovalPortOutcome>>,
}

#[derive(Default)]
struct CountingPolicy {
    broker: BrokerStandIn,
    calls: AtomicUsize,
    question_calls: AtomicUsize,
    refusal_calls: AtomicUsize,
    release_replies: Option<CancellationToken>,
}

type BrokerPayloads = (
    ApprovalContext,
    u64,
    ApprovalRequest,
    QuestionRequest,
    QuestionResponse,
    ManagedInteractionRefusal,
);

struct PendingRetirement;

impl RequestCancellationSignal for PendingRetirement {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

impl BrokerStandIn {
    #[expect(
        clippy::expect_used,
        reason = "A poisoned fixture capture must fail the test."
    )]
    fn record_approval(
        &self,
        context: ApprovalContext,
        request: ApprovalRequest,
    ) -> ApprovalPortOutcome {
        self.approval_contexts
            .lock()
            .expect("approval routing records")
            .push(context);
        self.accepted.lock().expect("capture lock").push(request);
        let decision = ApprovalPortOutcome::Selected {
            option_id: "allow-always".to_owned(),
            note: None,
        };
        self.decisions
            .lock()
            .expect("capture lock")
            .push(decision.clone());
        decision
    }
}

impl RequestPolicy<BrokerPayloads> for CountingPolicy {
    fn decide_approval(
        &self,
        context: ScopedApprovalContext<ApprovalContext>,
        request: ApprovalRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            if let Some(release) = &self.release_replies {
                release.cancelled().await;
            }
            Decision::Answer(self.broker.record_approval(context.context, request))
        })
    }

    fn decide_question(
        &self,
        _context: ScopedApprovalContext<ApprovalContext>,
        _request: QuestionRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        self.question_calls.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            if let Some(release) = &self.release_replies {
                release.cancelled().await;
            }
            Decision::Answer(QuestionResponse::Answered {
                content: [(
                    "q".to_owned(),
                    QuestionAnswerValue::SelectedOptions {
                        selected_option_ids: vec!["a".to_owned()],
                    },
                )]
                .into(),
            })
        })
    }

    fn operation_id(&self, context: &ApprovalContext) -> u64 {
        context.operation
    }

    fn binding_retirement(&self, _context: &ApprovalContext) -> Arc<dyn RequestCancellationSignal> {
        Arc::new(PendingRetirement)
    }

    fn bind_owner_scope(&self, context: &mut ApprovalContext, turn: ExactTurn) {
        context.scope = Some((turn.run.generation, turn.turn));
    }

    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        self.refusal_calls.fetch_add(1, Ordering::Relaxed);
        None
    }

    fn cancel_after_managed_refusal(
        &self,
        _context: ScopedApprovalContext<ApprovalContext>,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }

    fn stop_all(
        &self,
        _context: ApprovalContext,
        _turn: ExactTurn,
        _cause: StopRequestsCause,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}

impl InteractionPort for BrokerStandIn {
    type Context = ApprovalContext;
    type OperationId = u64;

    fn operation_id(context: &Self::Context) -> Self::OperationId {
        context.operation
    }
    fn binding_retirement(_context: &Self::Context) -> CancellationToken {
        CancellationToken::new()
    }

    fn bind_owner_scope(context: &mut Self::Context, generation: SessionGeneration, turn: TurnId) {
        context.scope = Some((generation, turn));
    }

    fn request_approval(
        &self,
        context: Self::Context,
        request: ApprovalRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, ApprovalPortOutcome> {
        Box::pin(async move { self.record_approval(context, request) })
    }

    fn request_question(
        &self,
        _context: Self::Context,
        _request: session_event_model::QuestionRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, session_event_model::QuestionResponse> {
        Box::pin(async { session_event_model::QuestionResponse::Cancelled })
    }

    #[expect(
        clippy::expect_used,
        reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
    )]
    fn record_refusal(
        &self,
        _context: Self::Context,
        refusal: RefusedApprovalOffer,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async move {
            *self.refused.lock().expect("capture lock") = Some(refusal);
        })
    }

    fn cancel_all(
        &self,
        _context: Self::Context,
        _reason: &'static str,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct DiscardingEventSink;

impl SessionEventSink for DiscardingEventSink {
    fn publish_skill_view(
        &self,
        _session_id: &str,
        _view: session_event_model::SkillView,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn begin_history_replay(&self, _session_id: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }

    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn publish(&self, _session_id: &str, _event: SessionEvent) -> Result<(), EventSinkClosed> {
        Ok(())
    }
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
async fn run_permission_fixture(
    mode: &str,
    operations: &[u64],
) -> (Arc<BrokerStandIn>, Vec<CapturedFrame>) {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("wire.jsonl");
    let port = Arc::new(BrokerStandIn::default());
    let client = FixtureClient::initialize(
        permission_fixture_launch(mode, &receipt),
        Arc::clone(&port),
        Arc::new(DiscardingEventSink),
        Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    run_permission_prompts(&client, root.path(), operations).await;
    (port, read_capture(&receipt))
}

fn permission_fixture_launch(mode: &str, receipt: &Path) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        executable: PathBuf::from("node"),
        arguments: vec![
            PERMISSION_FIXTURE.to_owned(),
            mode.to_owned(),
            receipt.to_string_lossy().into_owned(),
        ],
        environment: Vec::new(),
        persistence_target: ProviderPersistenceTarget::Disclosed(
            acp_provider_adapters::CURSOR_PERSISTENCE_DISCLOSURE,
        ),
    }
}

#[expect(
    clippy::expect_used,
    reason = "The wire fixture must open a session and prepare input."
)]
async fn run_permission_prompts(
    client: &PolicyFixtureClient<BrokerPayloads>,
    root: &Path,
    operations: &[u64],
) {
    client
        .create_session(root.to_path_buf())
        .await
        .expect("session opens");
    for &operation in operations {
        let result = client
            .submit_with_approval_dispatch_for_input(
                "fixture-session".to_owned(),
                session_event_model::InputId::generate(),
                acp_client_runtime::ProviderTurnInput::Prompt(
                    session_event_model::ProviderSubmission::plain(vec![
                        session_event_model::PromptContent::text("Run it".to_owned())
                            .expect("text prompt"),
                    ]),
                ),
                ApprovalContext {
                    operation,
                    scope: None,
                },
                None,
            )
            .await;
        assert!(result.is_ok(), "prompt result: {result:?}");
    }
    client.shutdown().await;
}

/// Renders the outcome in the whole response the agent received.
fn permission_outcome_kind(answer: &serde_json::Value) -> String {
    let field = |pointer: &str| answer.pointer(pointer).and_then(serde_json::Value::as_str);
    match field("/result/outcome/outcome") {
        Some("selected") => format!(
            "session/request_permission:selected({})",
            field("/result/outcome/optionId").unwrap_or("?")
        ),
        Some(other) => format!("session/request_permission:{other}"),
        None => "session/request_permission:malformed".to_owned(),
    }
}

#[tokio::test]
async fn duplicate_callback_in_a_batch_gets_one_reply_and_keeps_its_valid_sibling() {
    let (port, capture) = run_permission_fixture("duplicate-batch", &[1]).await;
    assert_duplicate_batch(&port, &capture);
}

#[tokio::test]
async fn duplicate_callback_in_a_batch_invokes_the_neutral_policy_once_per_request() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("wire.jsonl");
    let policy = Arc::new(CountingPolicy::default());
    let client = PolicyFixtureClient::<BrokerPayloads>::initialize(
        permission_fixture_launch("duplicate-batch", &receipt),
        policy.clone(),
        Arc::new(DiscardingEventSink),
        Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes with the neutral policy");
    run_permission_prompts(&client, root.path(), &[1]).await;
    // The first batch contributes IDs 91 and 92. The outstanding copy of 91
    // gets no call. After that batch is flushed, the new 91 gets the third call.
    assert_eq!(
        policy.calls.load(Ordering::Relaxed),
        3,
        "each unique wire request must invoke the neutral policy"
    );
    assert_duplicate_batch(&policy.broker, &read_capture(&receipt));
}

#[expect(
    clippy::expect_used,
    reason = "A missing approval lease invalidates the wire fixture."
)]
fn install_callback_turn(
    client: &AgentSessionClient<BrokerPayloads>,
    session: &str,
    operation: u64,
) -> OwnerApprovalLease<BrokerPayloads> {
    let turn = deterministic_turn_id(operation);
    let run = TransportRun {
        incarnation: OwnerIncarnation(turn.0),
        generation: SessionGeneration::from_number(1),
    };
    let wire = client.owner_wire();
    wire.open_route(run, session.to_owned());
    assert!(wire.activate_route(run));
    wire.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );
    client
        .owner_approval_bindings()
        .install(
            session.to_owned(),
            run,
            turn,
            ApprovalContext {
                operation,
                scope: None,
            },
        )
        .expect("approval lease for the eligible turn")
}

fn callback_tool_announcement(session: &str) -> Value {
    json!({"jsonrpc":"2.0", "method":"session/update", "params":{
        "sessionId":session, "update":{
            "sessionUpdate":"tool_call", "toolCallId":"shared-tool", "title":"Check",
            "kind":"execute", "status":"pending"
        }
    }})
}

fn cursor_callback_request(id: u64) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":"cursor/ask_question", "params":{
        "toolCallId":"shared-tool", "title":"Choose an answer",
        "questions":[{"id":"q", "prompt":"Choose", "options":[{"id":"a", "label":"A"}]}]
    }})
}

#[tokio::test]
async fn ambiguous_two_owner_callback_refuses_without_invoking_policy() {
    let policy = Arc::new(CountingPolicy::default());
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (client, mut peer) = open_wire_with_behavior::<BrokerPayloads>(
        policy.clone(),
        clock,
        Arc::new(acp_client_runtime::test_behavior::WithQuestions(
            acp_provider_adapters::CursorAcpBehavior,
        )),
    )
    .await;
    let _first_lease = install_callback_turn(&client, "first-session", 1);
    let _second_lease = install_callback_turn(&client, "second-session", 2);
    peer.send(callback_tool_announcement("first-session")).await;
    peer.send(callback_tool_announcement("second-session"))
        .await;
    peer.sync().await;
    assert_eq!(
        client
            .owner_wire()
            .resolve_callback("shared-tool", CallbackKind::Request),
        CallbackResolution::Ambiguous,
    );

    peer.send(cursor_callback_request(91)).await;

    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0", "id":91,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    peer.sync().await;
    assert_eq!(policy.calls.load(Ordering::Relaxed), 0);
    assert_eq!(policy.question_calls.load(Ordering::Relaxed), 0);
    assert_eq!(policy.refusal_calls.load(Ordering::Relaxed), 0);
    client.shutdown().await;
}

#[tokio::test]
async fn same_request_id_under_different_method_invokes_policy_once_each_and_drops_bare_cancel() {
    let release_replies = CancellationToken::new();
    let policy = Arc::new(CountingPolicy {
        release_replies: Some(release_replies.clone()),
        ..CountingPolicy::default()
    });
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (client, mut peer) = open_wire_with_behavior::<BrokerPayloads>(
        policy.clone(),
        clock,
        Arc::new(acp_client_runtime::test_behavior::WithQuestions(
            acp_provider_adapters::CursorAcpBehavior,
        )),
    )
    .await;
    let session = "batch-session";
    let _lease = install_callback_turn(&client, session, 1);
    peer.send(callback_tool_announcement(session)).await;
    peer.sync().await;

    let permission = json!({"jsonrpc":"2.0", "id":92, "method":"session/request_permission", "params":{
        "sessionId":session,
        "toolCall":{"toolCallId":"shared-tool", "title":"Check", "kind":"execute"},
        "options":[{"optionId":"allow-always", "name":"Always allow", "kind":"allow_always"}]
    }});
    let question = cursor_callback_request(92);
    peer.send(json!([permission, question, permission, question]))
        .await;
    peer.send(json!({"jsonrpc":"2.0", "method":"$/cancel_request", "params":{"requestId":92}}))
        .await;
    peer.sync().await;
    release_replies.cancel();

    let batch = peer.read().await;
    let replies = batch.as_array().expect("batch response");
    assert_eq!(replies.len(), 2, "one answer per claimed method: {batch}");
    assert!(
        replies.contains(&json!({"jsonrpc":"2.0","id":92,"result":{"outcome":{
            "outcome":"selected","optionId":"allow-always"
        }}}))
    );
    assert!(
        replies.contains(&json!({"jsonrpc":"2.0","id":92,"result":{"outcome":{
            "outcome":"answered","answers":[{"questionId":"q","selectedOptionIds":["a"]}]
        }}}))
    );
    peer.sync().await;
    assert_eq!(policy.calls.load(Ordering::Relaxed), 1);
    assert_eq!(policy.question_calls.load(Ordering::Relaxed), 1);
    client.shutdown().await;
}

#[expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "The fixture requires a batch, a single reused ID, and a readable broker capture."
)]
fn assert_duplicate_batch(port: &BrokerStandIn, capture: &[CapturedFrame]) {
    let received: Vec<_> = capture
        .iter()
        .filter(|frame| frame.agent_side == AgentSide::Received)
        .map(|captured| &captured.frame)
        .collect();
    let batch = received
        .iter()
        .find_map(|frame| frame.as_array())
        .expect("provider received a batch reply");
    let batch_ids: Vec<_> = batch.iter().map(|reply| &reply["id"]).collect();
    assert_eq!(
        batch_ids,
        [&serde_json::json!(91), &serde_json::json!(92)],
        "the duplicate gets no batch response slot: {batch:?}"
    );
    for reply in batch {
        assert_eq!(
            permission_outcome_kind(reply),
            "session/request_permission:selected(allow-always)"
        );
        assert!(reply.get("error").is_none(), "no internal error: {reply}");
    }
    let reused: Vec<_> = received.iter().filter(|reply| reply["id"] == 91).collect();
    assert_eq!(
        reused.len(),
        1,
        "a flushed ID may be reused on the next request"
    );
    assert_eq!(
        permission_outcome_kind(reused[0]),
        "session/request_permission:selected(allow-always)"
    );
    assert_eq!(port.accepted.lock().expect("broker calls").len(), 3);
}

#[tokio::test]
async fn identical_callback_after_flush_reaches_the_second_turn_once() {
    let (port, capture) = run_permission_fixture("two-turns", &[41, 42]).await;
    let reused_requests: Vec<_> = capture
        .iter()
        .filter(|record| {
            record.agent_side == AgentSide::Sent
                && record.frame["id"] == 91
                && record.frame["method"] == "session/request_permission"
        })
        .map(|record| &record.frame)
        .collect();
    assert!(
        matches!(reused_requests.as_slice(), [first, second] if first == second),
        "the provider must send the identical request in each turn"
    );
    let replies: Vec<_> = capture
        .iter()
        .filter(|record| record.agent_side == AgentSide::Received && record.frame["id"] == 91)
        .map(|record| permission_outcome_kind(&record.frame))
        .collect();
    assert_eq!(
        replies,
        ["session/request_permission:selected(allow-always)"; 2]
    );
    let contexts = port
        .approval_contexts
        .lock()
        .expect("approval routing records");
    assert_eq!(
        contexts
            .iter()
            .map(|context| context.operation)
            .collect::<Vec<_>>(),
        [41, 42],
        "each callback must reach its own turn exactly once"
    );
    assert!(
        matches!(contexts.as_slice(), [ApprovalContext { scope: Some((first_run, first_turn)), .. },
        ApprovalContext { scope: Some((second_run, second_turn)), .. }]
        if first_run == second_run && first_turn != second_turn),
        "both approvals must be bound to distinct turns in the same run: {contexts:?}"
    );
}

/// Records what the permission request caused inside the Router, at its place in the capture:
/// the approval request N6 handed the broker and the decision the broker handed back.
#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
fn record_broker_exchange(case: &mut TapCase, port: &BrokerStandIn) {
    let requests = port.accepted.lock().expect("capture lock").clone();
    assert!(!requests.is_empty(), "request reached the broker stand-in");
    for request in &requests {
        let option_ids = request
            .options
            .iter()
            .map(|option| option.option_id.as_str().to_owned())
            .collect::<Vec<_>>()
            .join(",");
        case.produced_with(
            RecordLayer::TypedOutcome,
            MessageFamily::ApprovalRequest,
            BROKER,
            &format!("ApprovalRequest(options={option_ids})"),
            serde_json::to_value(request).expect("request serializes"),
        );
    }
    // The whole decision the broker handed back (it has no serde, so its full Debug text).
    let decisions = port.decisions.lock().expect("capture lock").clone();
    assert_eq!(decisions.len(), 1, "one decision per request");
    let decision = decisions.first().expect("the one decision");
    case.consumed_with(
        RecordLayer::TypedInput,
        MessageFamily::ApprovalDecision,
        BROKER,
        "selected option allow-always",
        serde_json::json!({ "debug": format!("{decision:?}") }),
    );
}

/// Catalog: Program Design S3 "Approvals, both ways" and the N7 section: the
/// request goes to the broker as a vocabulary approval request, the selected
/// option comes back and answers the agent as an ACP permission outcome.
#[tokio::test]
async fn node_tap_permission_request_and_selected_option_round_trip() {
    let mut case = TapCase::new(
        ProtocolNode::N6AcpClient,
        "permission_request_selected_option",
        "N7 section and S3: N6 permission request -> N7 broker; N7 selected option -> N6 -> ACP outcome",
    );
    case.state_before(NodeStateSnapshot::new().field("pending_requests_at_broker", "none"));
    let (port, capture) = run_permission_fixture("persistent", &[1]).await;
    // The whole JSON-RPC request the agent sent, and the whole response it received.
    assert_eq!(
        frames_of(&capture, AgentSide::Sent, "session/request_permission"),
        vec![&serde_json::json!({
            "jsonrpc": "2.0", "id": 91, "method": "session/request_permission",
            "params": {
                "sessionId": "fixture-session",
                "toolCall": {
                    "toolCallId": "tool-1", "title": "Run command", "kind": "execute",
                    "rawInput": { "command": "echo safe", "api_key": "secret" }
                },
                "options": [{ "optionId": "allow-always", "name": "Always allow", "kind": "allow_always" }]
            }
        })],
        "the whole request the agent put on the wire"
    );
    // The outcome is the reply to the agent's own request, on its row (agent to N6).
    // The session and the prompt that opens the turn are fixture setup; the row is the approval.
    record_frames(
        &mut case,
        None,
        &capture,
        HELD_TURN_SETUP,
        &|method, reply| {
            (method == "session/request_permission").then(|| permission_outcome_kind(reply))
        },
        &mut |case, captured| {
            if captured.agent_side == AgentSide::Sent
                && captured.method() == Some("session/request_permission")
            {
                record_broker_exchange(case, &port);
            }
        },
    );
    case.state_after(NodeStateSnapshot::new().field("pending_requests_at_broker", "none"));
    let row = CatalogRowExpectation::new()
        .produces_with(
            MessageFamily::ApprovalRequest,
            BROKER,
            "ApprovalRequest(options=allow-always)",
            serde_json::json!({
                "requestId": "[\"fixture-session\",91]",
                "title": "Run command",
                "description": "command: echo safe",
                "subject": { "type": "tool_call", "toolCall": {
                    "toolCallId": "tool-1", "kind": "Execute", "title": "Run command" } },
                "optionsOrigin": "agentOffered",
                "options": [{
                    "optionId": "allow-always",
                    "label": "Always allow",
                    "choice": { "effect": "allow", "scope": { "persistent": {
                        "where_stored": "Cursor allowlist (Cursor decides whether global or per-project)" } } }
                }]
            }),
        )
        .produces_with(
            MessageFamily::AcpSessionUpdate,
            AGENT,
            "session/request_permission:selected(allow-always)",
            serde_json::json!({
                "jsonrpc": "2.0", "id": 91,
                "result": { "outcome": { "outcome": "selected", "optionId": "allow-always" } }
            }),
        )
        .state_after(NodeStateSnapshot::new().field("pending_requests_at_broker", "none"));
    case.finish(&row).assert_settled();
}
