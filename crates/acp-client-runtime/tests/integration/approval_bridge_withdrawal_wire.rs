//! Shipping `AgentSessionClient` + real `agent-client-protocol` SDK batch wire proofs (REV-02):
//! - Unwithdrawn refusals (uncarriable permission / unrouted session) deliver their exact ACP reply.
//! - Withdrawn requests hitting the async `commit` path retire silently with zero wire reply and
//!   free their `(peer_id, method)` claim for subsequent reuse.
//! - Actual 2-request JSON-RPC batches `[reqA, reqB]` over the real ACP SDK suppress withdrawn
//!   `reqA` and deliver ONLY live sibling `reqB`'s real reply on both the custody and commit paths.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use acp_client_runtime::{
    AgentSessionClient, ApprovalPortOutcome, EventSinkClosed, HistoryReplayFuture, SessionEventSink,
};
use approval_request_protocol::{DecidedBy, HolderEnding, OfferedOptionId};
use provider_session_machines::{
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
};
use router_clock::ManualClock;
use serde_json::{Value, json};
use session_event_model::{
    ApprovalRequest, QuestionRequest, QuestionResponse, SessionEvent, SkillView,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use switchboard_approval_ports::{
    ApprovalHarnessPort, MacWaitCause, ProviderAskEnding, ReplyHandoverKind, ReplyKind,
    ReplySubmissionKind, WaitReleaseKind,
};
use switchboard_harness_contracts::{
    ApprovalContext, Decision, ExactTurn, RequestCancellation, RequestCancellationSignal,
    RequestFuture, RequestPolicy, StopRequestsCause, TransportRun, TurnMembership,
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf, WriteHalf},
    sync::{Notify, oneshot},
};

use crate::{
    approval_bridge_support::{
        ConnectedWireFixture, SESSION, WirePayloads, deterministic_turn_id, setup_connected_client,
    },
    test_behavior::TestProviderBehavior,
};

struct LiveSignal;
impl RequestCancellationSignal for LiveSignal {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

struct NoopSink;
impl SessionEventSink for NoopSink {
    fn publish_skill_view(&self, _: &str, _: SkillView) -> Result<(), EventSinkClosed> {
        Ok(())
    }
    fn begin_history_replay(&self, _: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn publish(&self, _: &str, _: SessionEvent) -> Result<(), EventSinkClosed> {
        Ok(())
    }
}

struct GatedCall {
    entered: Notify,
    wait_cancel: bool,
    outcome: ApprovalPortOutcome,
    release: Mutex<Option<oneshot::Receiver<()>>>,
    entered_flag: Mutex<bool>,
}

impl GatedCall {
    async fn wait_entered(&self) {
        loop {
            let notified = self.entered.notified();
            if self.entered_flag.lock().is_ok_and(|flag| *flag) {
                return;
            }
            notified.await;
        }
    }
}

struct GatedApprovalPolicy {
    calls: Mutex<HashMap<String, Arc<GatedCall>>>,
}

impl GatedApprovalPolicy {
    fn new() -> Self {
        Self {
            calls: Mutex::new(HashMap::new()),
        }
    }

    fn register(
        &self,
        title: &str,
        wait_cancel: bool,
        outcome: ApprovalPortOutcome,
    ) -> (Arc<GatedCall>, oneshot::Sender<()>) {
        let (tx, rx) = oneshot::channel();
        let entry = Arc::new(GatedCall {
            entered: Notify::new(),
            wait_cancel,
            outcome,
            release: Mutex::new(Some(rx)),
            entered_flag: Mutex::new(false),
        });
        if let Ok(mut map) = self.calls.lock() {
            map.insert(title.to_owned(), Arc::clone(&entry));
        }
        (entry, tx)
    }
}

impl RequestPolicy<WirePayloads> for GatedApprovalPolicy {
    fn decide_approval(
        &self,
        _: ApprovalContext<u64>,
        request: ApprovalRequest,
        cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        let entry = self
            .calls
            .lock()
            .ok()
            .and_then(|map| map.get(&request.title).cloned());
        Box::pin(async move {
            let Some(entry) = entry else {
                return Decision::Answer(ApprovalPortOutcome::Cancelled);
            };
            if let Ok(mut flag) = entry.entered_flag.lock() {
                *flag = true;
            }
            entry.entered.notify_waiters();
            if entry.wait_cancel {
                cancellation.request.cancelled().await;
            }
            let rx = entry.release.lock().ok().and_then(|mut slot| slot.take());
            if let Some(rx) = rx {
                let _ = rx.await;
            }
            Decision::Answer(entry.outcome.clone())
        })
    }
    fn decide_question(
        &self,
        _: ApprovalContext<u64>,
        _: QuestionRequest,
        _: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        Box::pin(async { Decision::Answer(QuestionResponse::Cancelled) })
    }
    fn operation_id(&self, context: &u64) -> u64 {
        *context
    }
    fn binding_retirement(&self, _: &u64) -> Arc<dyn RequestCancellationSignal> {
        Arc::new(LiveSignal)
    }
    fn bind_owner_scope(&self, _: &mut u64, _: ExactTurn) {}
    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        None
    }
    fn cancel_after_managed_refusal(&self, _: ApprovalContext<u64>) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
    fn stop_all(&self, _: u64, _: ExactTurn, _: StopRequestsCause) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct WirePeer {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
}

impl WirePeer {
    fn new(stream: DuplexStream) -> Self {
        let (read, writer) = tokio::io::split(stream);
        Self {
            lines: BufReader::new(read).lines(),
            writer,
        }
    }

    async fn read(&mut self) -> Result<Value, String> {
        let line = self
            .lines
            .next_line()
            .await
            .map_err(|err| format!("read line: {err}"))?
            .ok_or_else(|| "wire closed".to_owned())?;
        serde_json::from_str(&line).map_err(|err| format!("parse json: {err}"))
    }

    async fn send(&mut self, msg: Value) -> Result<(), String> {
        self.writer
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .map_err(|err| format!("write: {err}"))?;
        self.writer
            .flush()
            .await
            .map_err(|err| format!("flush: {err}"))
    }

    async fn sync(&mut self, tag: &str) -> Result<Value, String> {
        self.send(json!({"jsonrpc":"2.0","id":tag,"method":"unknown/sync","params":{}}))
            .await?;
        self.read().await
    }
}

fn tool_call_frame(tool_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": tool_id,
                "title": "Tool",
                "kind": "execute",
                "status": "pending"
            }
        }
    })
}

fn permission_frame(id: u64, session: &str, tool_id: &str, title: &str, options: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": {"toolCallId": tool_id, "title": title, "kind": "execute"},
            "options": options
        }
    })
}

fn allow_options() -> Value {
    json!([{"optionId": "allow", "name": "Allow", "kind": "allow_once"}])
}

async fn setup_gated_shipping_client(
    policy: Arc<GatedApprovalPolicy>,
) -> Result<
    (
        AgentSessionClient<WirePayloads>,
        WirePeer,
        TransportRun,
        TurnId,
    ),
    String,
> {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z"
            .parse()
            .map_err(|err| format!("timestamp: {err}"))?,
    ));
    let (client_stream, agent_stream) = tokio::io::duplex(64 * 1024);
    let mut peer = WirePeer::new(agent_stream);
    let init_fut = AgentSessionClient::initialize_in_process(
        client_stream,
        tokio::spawn(std::future::pending()),
        policy,
        Arc::new(NoopSink),
        Arc::new(TestProviderBehavior),
        clock,
    );
    let (client_res, handshake_res) = tokio::join!(init_fut, async {
        let init_req = peer.read().await?;
        if init_req.get("method").and_then(Value::as_str) != Some("initialize") {
            return Err(format!("expected initialize, got {init_req}"));
        }
        let init_id = init_req
            .get("id")
            .cloned()
            .ok_or_else(|| "missing initialize id".to_owned())?;
        peer.send(json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": false},
                "agentInfo": {"name": "scripted-shipping", "version": "1.0.0"}
            }
        }))
        .await
    });
    handshake_res?;
    let client = client_res.map_err(|err| format!("initialize client: {err}"))?;

    let turn = deterministic_turn_id(70);
    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(70)),
        generation: SessionGeneration::from_number(1),
    };
    let wire = client.owner_wire();
    wire.open_route(run, SESSION.to_owned());
    if !wire.activate_route(run) {
        return Err("activate_route failed".to_owned());
    }
    wire.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );
    Ok((client, peer, run, turn))
}

#[tokio::test]
async fn shipping_handler_distinguishes_unwithdrawn_refusal_from_withdrawn_silent_retirement() {
    let policy = Arc::new(GatedApprovalPolicy::new());
    let (client, mut peer, run, turn) = setup_gated_shipping_client(Arc::clone(&policy))
        .await
        .expect("shipping client");
    let _lease = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn, 1)
        .expect("lease");

    peer.send(tool_call_frame("tool-refusal-distinction"))
        .await
        .expect("tool update");
    assert_eq!(
        peer.sync("sync-init").await.expect("sync")["id"],
        "sync-init"
    );

    // 1) Unwithdrawn uncarriable refusal (empty options) delivers its expected ACP cancel reply.
    peer.send(permission_frame(
        601,
        SESSION,
        "tool-refusal-distinction",
        "Empty options",
        json!([]),
    ))
    .await
    .expect("send uncarriable");
    assert_eq!(
        peer.read().await.expect("refusal reply"),
        json!({"jsonrpc":"2.0","id":601,"result":{"outcome":{"outcome":"cancelled"}}})
    );

    // 2) Unwithdrawn request for an unrouted session hits `ProviderRequestSessionGuard` -> error reply.
    peer.send(permission_frame(
        602,
        "unrouted-session",
        "tool-unrouted",
        "Unrouted",
        allow_options(),
    ))
    .await
    .expect("send unrouted");
    let unrouted_reply = peer.read().await.expect("unrouted error");
    assert_eq!(unrouted_reply["id"], 602);
    assert!(unrouted_reply["error"].is_object());

    // 3) Withdrawn request reaching shipping `response_guard.commit` returns `PeerWithdrawn`:
    //    emits ZERO wire reply and silently retires `(peer_id: 610, method)` for reuse.
    let (withdrawn_call, release_withdrawn) =
        policy.register("Withdrawn commit", true, ApprovalPortOutcome::Cancelled);
    peer.send(permission_frame(
        610,
        SESSION,
        "tool-refusal-distinction",
        "Withdrawn commit",
        allow_options(),
    ))
    .await
    .expect("send withdrawn ask");
    withdrawn_call.wait_entered().await;

    peer.send(json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":610}}))
        .await
        .expect("send cancel");
    release_withdrawn.send(()).expect("release withdrawn call");

    let next_frame = peer.sync("sync-after-withdrawn").await.expect("sync");
    assert_eq!(
        next_frame["id"], "sync-after-withdrawn",
        "withdrawn request 610 must produce zero ACP reply before sync frame: {next_frame}"
    );

    let (_reused_call, release_reused) = policy.register(
        "Reused id live",
        false,
        ApprovalPortOutcome::Selected {
            option_id: "allow".to_owned(),
            note: None,
        },
    );
    release_reused.send(()).expect("release reused");
    peer.send(permission_frame(
        610,
        SESSION,
        "tool-refusal-distinction",
        "Reused id live",
        allow_options(),
    ))
    .await
    .expect("send reused ask");
    assert_eq!(
        peer.read().await.expect("reused reply"),
        json!({"jsonrpc":"2.0","id":610,"result":{"outcome":{"outcome":"selected","optionId":"allow"}}})
    );
}

#[tokio::test]
async fn real_sdk_jsonrpc_batch_suppresses_withdrawn_member_and_delivers_live_sibling_only() {
    // Part A: Real JSON-RPC batch `[701, 702]` through shipping `AgentSessionClient` + custody.
    let ConnectedWireFixture {
        client,
        mut peer,
        custody,
        harness,
        custody_values,
        run,
        turn,
        ..
    } = setup_connected_client().await;
    let _lease = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn, 1)
        .expect("lease");
    peer.send(tool_call_frame("tool-batch-custody")).await;
    peer.sync().await;

    peer.send(json!([
        permission_frame(
            701,
            SESSION,
            "tool-batch-custody",
            "Batch A withdrawn",
            allow_options()
        ),
        permission_frame(
            702,
            SESSION,
            "tool-batch-custody",
            "Batch B live",
            allow_options()
        )
    ]))
    .await;
    let waits = custody.wait_admitted(2).await;

    peer.send(json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":701}}))
        .await;
    let withdrawn_wait = custody
        .wait_ended_event(MacWaitCause::AgentAskWithdrawn)
        .await;
    assert_eq!(withdrawn_wait, waits[0]);
    let release =
        harness.release_unstarted_wait(custody_values.release_unstarted_wait(waits[0].clone()));
    assert_eq!(release.kind(), WaitReleaseKind::ReleasedWithoutReply);

    let decider = DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-00000000bb71"
            .parse()
            .expect("person id"),
    };
    let handover = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[1].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(1).expect("option 1"),
                by: decider,
            },
        }),
    ));
    assert_eq!(
        handover.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!([{"jsonrpc":"2.0","id":702,"result":{"outcome":{"outcome":"selected","optionId":"allow"}}}]),
        "real SDK batch reply must suppress withdrawn member 701 and deliver ONLY live sibling 702"
    );

    // Part B: Real JSON-RPC batch `[711, 712]` hitting shipping `response_guard.commit` (`PeerWithdrawn` vs `Open`).
    let policy = Arc::new(GatedApprovalPolicy::new());
    let (gated_client, mut gated_peer, gated_run, gated_turn) =
        setup_gated_shipping_client(Arc::clone(&policy))
            .await
            .expect("gated client");
    let _gated_lease = gated_client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), gated_run, gated_turn, 1)
        .expect("gated lease");
    gated_peer
        .send(tool_call_frame("tool-batch-commit"))
        .await
        .expect("tool update");
    assert_eq!(
        gated_peer.sync("sync-batch-commit").await.expect("sync")["id"],
        "sync-batch-commit"
    );

    let (batch_a, release_a) =
        policy.register("Batch commit A", true, ApprovalPortOutcome::Cancelled);
    let (batch_b, release_b) = policy.register(
        "Batch commit B",
        false,
        ApprovalPortOutcome::Selected {
            option_id: "allow".to_owned(),
            note: None,
        },
    );
    gated_peer
        .send(json!([
            permission_frame(
                711,
                SESSION,
                "tool-batch-commit",
                "Batch commit A",
                allow_options()
            ),
            permission_frame(
                712,
                SESSION,
                "tool-batch-commit",
                "Batch commit B",
                allow_options()
            )
        ]))
        .await
        .expect("send commit batch");
    batch_a.wait_entered().await;
    batch_b.wait_entered().await;

    gated_peer
        .send(json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":711}}))
        .await
        .expect("cancel batch A");
    release_a.send(()).expect("release A");
    release_b.send(()).expect("release B");

    assert_eq!(
        gated_peer.read().await.expect("batch commit reply"),
        json!([{"jsonrpc":"2.0","id":712,"result":{"outcome":{"outcome":"selected","optionId":"allow"}}}]),
        "real SDK commit-path batch reply must suppress PeerWithdrawn member 711 and deliver ONLY live sibling 712"
    );
}

#[path = "ephemeral_side_question.rs"]
mod side_question;
