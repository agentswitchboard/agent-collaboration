//! Shared in-process real `agent-client-protocol` fixture for V11 rows 5, 7, 8 wire proofs.

#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "integration test fixtures fail directly on unexpected frames or missing test state"
)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use crate::{
    AcpRequestPayloads, AgentSessionClient, ApprovalPortOutcome, EventSinkClosed,
    HistoryReplayFuture, ProviderBehavior, SessionEventSink,
    approval_bridge::{
        AcpApprovalCustodyAttachment, AcpApprovalHarness, AskingRun, OpenAskCount, UnansweredAsk,
        UnansweredAskSink,
    },
};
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
    ApprovalAsk, ApprovalCustodyPort, CustodyApprovalValues, MacWaitCause, MacWaitEnded,
    ReplyHandleUnavailable, WaitingRequestId, approval_value_builders,
};
use switchboard_harness_contracts::{
    ApprovalContext, Decision, ExactTurn, RequestCancellation, RequestCancellationSignal,
    RequestFuture, RequestPolicy, StopRequestsCause, TransportRun, TurnMembership,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf},
    sync::Notify,
};
use workspace_ids::RequestId;

use crate::test_behavior::TestProviderBehavior;

pub const SESSION: &str = "wire-session-1";

pub struct WirePayloads;
impl switchboard_harness_contracts::RequestPolicyPayloads for WirePayloads {
    type Context = u64;
    type OperationId = u64;
    type ApprovalRequest = ApprovalRequest;
    type QuestionRequest = QuestionRequest;
    type QuestionResponse = QuestionResponse;
    type ManagedRefusal = ManagedInteractionRefusal;
}

pub struct LiveSignal;
impl RequestCancellationSignal for LiveSignal {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

/// What the policy says of an ask that didn't enter custody.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum OutsideCustody {
    ManagedRefusal,
    Unavailable,
}

struct ManagedRefusalPolicy {
    outside_custody: OutsideCustody,
    managed_cancel_calls: Arc<AtomicUsize>,
}

impl RequestPolicy<WirePayloads> for ManagedRefusalPolicy {
    fn decide_approval(
        &self,
        _context: ApprovalContext<u64>,
        _request: ApprovalRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        let answer = match self.outside_custody {
            OutsideCustody::ManagedRefusal => ApprovalPortOutcome::Cancelled,
            OutsideCustody::Unavailable => ApprovalPortOutcome::Unavailable,
        };
        Box::pin(async { Decision::Answer(answer) })
    }
    fn decide_question(
        &self,
        _context: ApprovalContext<u64>,
        _request: QuestionRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        Box::pin(async { Decision::Answer(QuestionResponse::Cancelled) })
    }
    fn operation_id(&self, context: &u64) -> u64 {
        *context
    }
    fn binding_retirement(&self, _context: &u64) -> Arc<dyn RequestCancellationSignal> {
        Arc::new(LiveSignal)
    }
    fn bind_owner_scope(&self, _context: &mut u64, _turn: ExactTurn) {}
    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        (self.outside_custody == OutsideCustody::ManagedRefusal)
            .then_some(ManagedInteractionRefusal::ApprovalsUnavailableOnBuild)
    }
    fn cancel_after_managed_refusal(
        &self,
        _context: ApprovalContext<u64>,
    ) -> RequestFuture<'_, ()> {
        self.managed_cancel_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
    fn stop_all(
        &self,
        _context: u64,
        _turn: ExactTurn,
        _cause: StopRequestsCause,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct NoopSink;
impl SessionEventSink for NoopSink {
    fn publish_skill_view(
        &self,
        _session_id: &str,
        _view: SkillView,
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

pub struct ScriptedCustody {
    pub admitted: Mutex<Vec<ApprovalAsk>>,
    pub ended: Mutex<Vec<(WaitingRequestId, MacWaitCause)>>,
    pub unavailable: Mutex<Vec<WaitingRequestId>>,
    notify: Notify,
}

impl ScriptedCustody {
    #[expect(
        clippy::new_without_default,
        reason = "A fixture is built where its test names it."
    )]
    pub fn new() -> Self {
        Self {
            admitted: Mutex::new(Vec::new()),
            ended: Mutex::new(Vec::new()),
            unavailable: Mutex::new(Vec::new()),
            notify: Notify::new(),
        }
    }

    pub async fn wait_admitted(&self, count: usize) -> Vec<WaitingRequestId> {
        loop {
            let notified = self.notify.notified();
            {
                let guard = self.admitted.lock().expect("lock");
                if guard.len() >= count {
                    return guard
                        .iter()
                        .map(|ask| ask.waiting_request().clone())
                        .collect();
                }
            }
            notified.await;
        }
    }

    pub async fn wait_ended_event(&self, expected_cause: MacWaitCause) -> WaitingRequestId {
        loop {
            let notified = self.notify.notified();
            {
                let guard = self.ended.lock().expect("lock");
                if let Some((id, _)) = guard.iter().find(|(_, cause)| *cause == expected_cause) {
                    return id.clone();
                }
            }
            notified.await;
        }
    }

    pub async fn wait_unavailable_event(&self, expected: &WaitingRequestId) {
        loop {
            let notified = self.notify.notified();
            {
                let guard = self.unavailable.lock().expect("lock");
                if guard.iter().any(|id| id == expected) {
                    return;
                }
            }
            notified.await;
        }
    }
}

impl ApprovalCustodyPort for ScriptedCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.admitted.lock().expect("lock").push(ask);
        self.notify.notify_waiters();
    }

    fn wait_ended(&self, event: MacWaitEnded) {
        self.ended.lock().expect("lock").push(event.into_parts());
        self.notify.notify_waiters();
    }

    fn reply_handle_unavailable(&self, observation: ReplyHandleUnavailable) {
        self.unavailable
            .lock()
            .expect("lock")
            .push(observation.into_waiting_request());
        self.notify.notify_waiters();
    }
}

/// What the harness told an endpoint about asks nobody answered.
#[derive(Default)]
pub struct RecordedUnansweredAsks {
    pub ended: Mutex<Vec<(AskingRun, UnansweredAsk)>>,
    pub counts: Mutex<Vec<OpenAskCount>>,
}

impl RecordedUnansweredAsks {
    pub fn ended(&self) -> Vec<UnansweredAsk> {
        let ended = self.ended.lock().expect("lock");
        ended.iter().map(|(_, ask)| ask.clone()).collect()
    }

    /// The open-ask counts in the order they were taken.
    pub fn open(&self) -> Vec<usize> {
        let mut counts = self.counts.lock().expect("lock").clone();
        counts.sort_by_key(|count| count.order);
        counts.iter().map(|count| count.open).collect()
    }
}

impl UnansweredAskSink for RecordedUnansweredAsks {
    fn ask_ended_without_answer(&self, run: AskingRun, ask: UnansweredAsk) {
        self.ended.lock().expect("lock").push((run, ask));
    }

    fn open_asks_changed(&self, count: OpenAskCount) {
        self.counts.lock().expect("lock").push(count);
    }
}

pub struct ScriptedPeer {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
}

impl ScriptedPeer {
    pub fn new(stream: DuplexStream) -> Self {
        let (read, writer) = tokio::io::split(stream);
        Self {
            lines: BufReader::new(read).lines(),
            writer,
        }
    }

    pub async fn read(&mut self) -> Value {
        let line = self
            .lines
            .next_line()
            .await
            .expect("read line")
            .expect("pipe open");
        serde_json::from_str(&line).expect("json frame")
    }

    pub async fn send(&mut self, msg: Value) {
        self.writer
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .expect("write");
        self.writer.flush().await.expect("flush");
    }

    pub async fn sync(&mut self) {
        self.send(json!({"jsonrpc":"2.0","id":"sync-check","method":"unknown/sync","params":{}}))
            .await;
        let reply = self.read().await;
        assert_eq!(reply["id"], "sync-check");
    }

    pub async fn answer_initialize(&mut self) {
        let init_req = self.read().await;
        assert_eq!(init_req["method"], "initialize");
        self.send(json!({
            "jsonrpc": "2.0",
            "id": init_req["id"],
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": false},
                "agentInfo": {"name": "scripted", "version": "1.0.0"}
            }
        }))
        .await;
    }
}

pub async fn open_scripted_wire<P: AcpRequestPayloads>(
    policy: Arc<dyn RequestPolicy<P>>,
    clock: Arc<ManualClock>,
) -> (AgentSessionClient<P>, ScriptedPeer) {
    open_scripted_wire_of(policy, Arc::new(TestProviderBehavior), clock).await
}

/// A scripted wire whose agent behaves as `behavior` declares.
pub async fn open_scripted_wire_of<P: AcpRequestPayloads>(
    policy: Arc<dyn RequestPolicy<P>>,
    behavior: Arc<dyn ProviderBehavior>,
    clock: Arc<ManualClock>,
) -> (AgentSessionClient<P>, ScriptedPeer) {
    let (client_stream, agent_stream) = tokio::io::duplex(64 * 1024);
    let mut peer = ScriptedPeer::new(agent_stream);
    let init = AgentSessionClient::initialize_in_process(
        client_stream,
        tokio::spawn(std::future::pending()),
        policy,
        Arc::new(NoopSink),
        behavior,
        clock,
    );
    let (client, ()) = tokio::join!(init, peer.answer_initialize());
    (client.expect("connected client"), peer)
}

pub struct ConnectedWireFixture {
    pub client: AgentSessionClient<WirePayloads>,
    pub peer: ScriptedPeer,
    pub custody: Arc<ScriptedCustody>,
    pub harness: Arc<AcpApprovalHarness>,
    pub custody_values: CustodyApprovalValues,
    pub managed_cancel_calls: Arc<AtomicUsize>,
    pub unanswered_asks: Arc<RecordedUnansweredAsks>,
    pub run: TransportRun,
    pub turn: TurnId,
}

pub fn deterministic_turn_id(seq: u64) -> TurnId {
    TurnId(uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_735_689_600 + seq,
        0,
    )))
}

pub async fn setup_connected_client() -> ConnectedWireFixture {
    setup_connected_client_of(
        Arc::new(TestProviderBehavior),
        OutsideCustody::ManagedRefusal,
    )
    .await
}

/// A connected client whose agent behaves as `behavior` declares.
pub async fn setup_connected_client_of(
    behavior: Arc<dyn ProviderBehavior>,
    outside_custody: OutsideCustody,
) -> ConnectedWireFixture {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let (harness_values, custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let custody = Arc::new(ScriptedCustody::new());
    let unanswered_asks = Arc::new(RecordedUnansweredAsks::default());
    let attachment = AcpApprovalCustodyAttachment::new(
        Arc::clone(&custody) as Arc<dyn ApprovalCustodyPort + Send + Sync>,
        Arc::clone(&harness),
        harness_values,
        clock.clone(),
    )
    .for_endpoint(Arc::clone(&unanswered_asks) as Arc<dyn UnansweredAskSink>);
    let binding_nonce: RequestId = "01900000-0000-7000-8000-000000000777"
        .parse()
        .expect("nonce");
    let binding = owner_values.allocate_session_binding(binding_nonce);
    attachment.register_local_session_binding(SESSION.to_owned(), binding);

    let managed_cancel_calls = Arc::new(AtomicUsize::new(0));
    let policy: Arc<dyn RequestPolicy<WirePayloads>> = Arc::new(ManagedRefusalPolicy {
        outside_custody,
        managed_cancel_calls: Arc::clone(&managed_cancel_calls),
    });
    let (client, peer) = open_scripted_wire_of(policy, behavior, clock).await;
    client.attach_approval_custody(attachment);

    let turn = deterministic_turn_id(1);
    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(1)),
        generation: SessionGeneration::from_number(1),
    };
    let wire = client.owner_wire();
    wire.open_route(run, SESSION.to_owned());
    assert!(wire.activate_route(run));
    wire.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );
    ConnectedWireFixture {
        client,
        peer,
        custody,
        harness,
        custody_values,
        managed_cancel_calls,
        unanswered_asks,
        run,
        turn,
    }
}
