//! A controlled peer on the production ACP connection and an injected policy.
#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "An invalid fixture message or closed channel fails the scenario at the wire step."
)]

use crate::acp_owner_fixture::PolicyFixtureClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderPromptOutcome,
    ExternalProviderRuntimeError, HistoryReplayFuture, ProviderTurnInput, SessionEventSink,
};
use agent_client_protocol::schema::v1::RequestId;
use serde_json::{Value, json};
use session_event_model::{
    ApprovalRequest, InputId, PromptContent, ProviderSubmission, QuestionRequest, QuestionResponse,
    SessionEvent, SkillView, managed_interaction_refusal::ManagedInteractionRefusal,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};
use switchboard_harness_contracts::{
    ApprovalContext, AuthorizationTarget, Decision, DispatchAuthorization, ExactScope, ExactTurn,
    RequestCancellation, RequestCancellationSignal, RequestDecisionRefusal, RequestFuture,
    RequestPolicy, StopRequestsCause,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf},
    sync::{Notify, oneshot},
};

type Payloads = (
    u64,
    u64,
    ApprovalRequest,
    QuestionRequest,
    QuestionResponse,
    ManagedInteractionRefusal,
);
pub(super) type Client = PolicyFixtureClient<Payloads>;
type PromptResult = Result<ExternalProviderPromptOutcome, ExternalProviderRuntimeError>;
pub(super) const SESSION: &str = "fixture-session";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PolicyEvent {
    Started {
        request: u64,
        operation: u64,
        scope: ExactScope,
    },
    ScopeCancelled(u64),
    RequestCancelled(u64),
    Finished(u64),
    StopFinished(u64),
    Refused(u64, RequestDecisionRefusal),
    Stopped {
        operation: u64,
        turn: ExactTurn,
        cause: StopRequestsCause,
    },
    ManagedCancel {
        operation: u64,
        queued: Option<RequestId>,
    },
}

pub(super) enum DecisionPlan {
    Refuse(RequestDecisionRefusal),
    Hold(oneshot::Receiver<()>),
    HoldAfterScopeEnd(oneshot::Receiver<()>),
    WaitForScopeEnd,
}

#[derive(Default)]
pub(super) struct Policy {
    plans: Mutex<BTreeMap<u64, DecisionPlan>>,
    held_stops: Mutex<BTreeMap<u64, oneshot::Receiver<()>>>,
    events: Mutex<Vec<PolicyEvent>>,
    changed: Notify,
    // The managed batch's first query belongs to its ordinary sibling.
    managed_query: AtomicUsize,
    client: OnceLock<Weak<Client>>,
    factory_gate: Mutex<Option<FactoryGate>>,
}

struct FactoryGate {
    reached: oneshot::Sender<(ExactTurn, Arc<dyn RequestCancellationSignal>)>,
    release: std::sync::mpsc::Receiver<()>,
    reentered: oneshot::Sender<bool>,
}

pub(super) type FactoryProbe = (
    oneshot::Receiver<(ExactTurn, Arc<dyn RequestCancellationSignal>)>,
    std::sync::mpsc::Sender<()>,
    oneshot::Receiver<bool>,
);

impl Policy {
    pub(super) fn managed_batch() -> Self {
        Self {
            managed_query: AtomicUsize::new(1),
            ..Self::default()
        }
    }

    pub(super) fn managed_first() -> Self {
        Self {
            managed_query: AtomicUsize::new(2),
            ..Self::default()
        }
    }

    pub(super) fn hold_factory(&self) -> FactoryProbe {
        let (reached, observe) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let (reentered, observe_reentry) = oneshot::channel();
        assert!(
            locked(&self.factory_gate)
                .replace(FactoryGate {
                    reached,
                    release: wait,
                    reentered,
                })
                .is_none()
        );
        (observe, release, observe_reentry)
    }

    fn reenter_from_factory(
        &self,
        context: &ApprovalContext<u64>,
        scope_signal: Arc<dyn RequestCancellationSignal>,
    ) {
        let gate = locked(&self.factory_gate).take();
        let (Some(gate), ExactScope::Turn(turn)) = (gate, context.scope) else {
            return;
        };
        assert!(gate.reached.send((turn, scope_signal)).is_ok());
        gate.release
            .recv()
            .expect("release the synchronous policy factory");
        let client = self
            .client
            .get()
            .and_then(Weak::upgrade)
            .expect("active factory client");
        let authorization = DispatchAuthorization {
            incarnation: turn.run.incarnation,
            run: turn.run.generation,
            input_id: InputId::generate(),
            authorization_seq: 1,
            target: AuthorizationTarget::ExistingTurn { turn: turn.turn },
        };
        let no_cancel = client
            .owner_approval_bindings()
            .begin_cancel(SESSION, &authorization)
            .is_none();
        assert!(gate.reentered.send(no_cancel).is_ok());
    }

    pub(super) fn plan(&self, id: u64, plan: DecisionPlan) {
        assert!(locked(&self.plans).insert(id, plan).is_none());
    }

    pub(super) fn hold_answer(&self, id: u64) -> oneshot::Sender<()> {
        let (release, wait) = oneshot::channel();
        self.plan(id, DecisionPlan::Hold(wait));
        release
    }

    pub(super) fn hold_answer_until_scope_end(&self, id: u64) -> oneshot::Sender<()> {
        let (release, wait) = oneshot::channel();
        self.plan(id, DecisionPlan::HoldAfterScopeEnd(wait));
        release
    }

    pub(super) fn hold_stop(&self, operation: u64) -> oneshot::Sender<()> {
        let (release, wait) = oneshot::channel();
        assert!(locked(&self.held_stops).insert(operation, wait).is_none());
        release
    }

    pub(super) fn events(&self) -> Vec<PolicyEvent> {
        locked(&self.events).clone()
    }

    pub(super) async fn observe(&self, find: impl Fn(&PolicyEvent) -> bool) -> PolicyEvent {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(event) = locked(&self.events)
                .iter()
                .find(|event| find(event))
                .cloned()
            {
                return event;
            }
            notified.await;
        }
    }

    fn record(&self, event: PolicyEvent) {
        locked(&self.events).push(event);
        self.changed.notify_waiters();
    }

    async fn decide<Reply>(
        &self,
        context: ApprovalContext<u64>,
        request_id: &str,
        cancellation: RequestCancellation,
        answer: Reply,
    ) -> Decision<Reply> {
        let (_, request): (String, u64) =
            serde_json::from_str(request_id).expect("canonical session and peer request ID");
        let plan = locked(&self.plans).remove(&request);
        self.record(PolicyEvent::Started {
            request,
            operation: context.context,
            scope: context.scope,
        });
        let result = match plan {
            Some(DecisionPlan::Refuse(refusal)) => {
                self.record(PolicyEvent::Refused(request, refusal));
                Decision::Refused(refusal)
            }
            Some(DecisionPlan::Hold(mut release)) => {
                tokio::select! {
                    () = cancellation.turn.cancelled() => {
                        self.record(PolicyEvent::ScopeCancelled(request));
                        release.await.expect("release the old decision");
                    }
                    () = cancellation.request.cancelled() => {
                        assert!(!cancellation.turn.is_cancelled(), "cancellation is local to the request");
                        self.record(PolicyEvent::RequestCancelled(request));
                    }
                    result = &mut release => result.expect("release the live decision"),
                }
                Decision::Answer(answer)
            }
            Some(DecisionPlan::WaitForScopeEnd) => {
                cancellation.turn.cancelled().await;
                self.record(PolicyEvent::ScopeCancelled(request));
                Decision::Answer(answer)
            }
            Some(DecisionPlan::HoldAfterScopeEnd(release)) => {
                cancellation.turn.cancelled().await;
                self.record(PolicyEvent::ScopeCancelled(request));
                release
                    .await
                    .expect("release the held responder after scope end");
                Decision::Answer(answer)
            }
            None => Decision::Answer(answer),
        };
        self.record(PolicyEvent::Finished(request));
        result
    }
}

impl RequestPolicy<Payloads> for Policy {
    fn decide_approval(
        &self,
        context: ApprovalContext<u64>,
        request: ApprovalRequest,
        cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        self.reenter_from_factory(&context, Arc::clone(&cancellation.turn));
        Box::pin(async move {
            self.decide(
                context,
                &request.request_id,
                cancellation,
                ApprovalPortOutcome::Selected {
                    option_id: "allow".into(),
                    note: None,
                },
            )
            .await
        })
    }

    fn decide_question(
        &self,
        context: ApprovalContext<u64>,
        request: QuestionRequest,
        cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        Box::pin(async move {
            self.decide(
                context,
                &request.request_id,
                cancellation,
                QuestionResponse::Declined,
            )
            .await
        })
    }

    fn operation_id(&self, context: &u64) -> u64 {
        *context
    }

    fn binding_retirement(&self, _context: &u64) -> Arc<dyn RequestCancellationSignal> {
        Arc::new(LiveBinding)
    }

    fn bind_owner_scope(&self, _context: &mut u64, _turn: ExactTurn) {}

    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        self.managed_query
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |query| {
                (query != 0).then(|| query + 1)
            })
            .ok()
            .filter(|query| *query == 2)
            .map(|_| ManagedInteractionRefusal::SessionWithoutApprovals)
    }

    fn cancel_after_managed_refusal(&self, context: ApprovalContext<u64>) -> RequestFuture<'_, ()> {
        Box::pin(async move {
            let client = self
                .client
                .get()
                .and_then(Weak::upgrade)
                .expect("active policy client");
            self.record(PolicyEvent::ManagedCancel {
                operation: context.context,
                queued: client.managed_permission_enqueued_for_test(),
            });
            client
                .cancel_active_prompt(SESSION.into())
                .await
                .expect("managed cancel on the real owner");
        })
    }

    fn stop_all(
        &self,
        operation: u64,
        turn: ExactTurn,
        cause: StopRequestsCause,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async move {
            self.record(PolicyEvent::Stopped {
                operation,
                turn,
                cause,
            });
            let wait = locked(&self.held_stops).remove(&operation);
            if let Some(wait) = wait {
                wait.await.expect("release policy stop");
            }
            self.record(PolicyEvent::StopFinished(operation));
        })
    }
}

struct LiveBinding;

impl RequestCancellationSignal for LiveBinding {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().expect("test policy state")
}

pub(super) struct Peer {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
}

impl Peer {
    pub(super) async fn read(&mut self) -> Value {
        let line = self
            .lines
            .next_line()
            .await
            .expect("read raw provider input")
            .expect("ACP pipe open");
        serde_json::from_str(&line).expect("valid wire frame")
    }

    pub(super) async fn send(&mut self, message: Value) {
        self.writer
            .write_all(format!("{message}\n").as_bytes())
            .await
            .expect("write raw frame");
        self.writer.flush().await.expect("flush raw frame");
    }

    pub(super) async fn respond(&mut self, request: &Value, result: Value) {
        self.send(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
            .await;
    }

    pub(super) async fn sync(&mut self) {
        self.send(json!({"jsonrpc":"2.0","id":"fixture-sync","method":"fixture/sync","params":{}}))
            .await;
        let reply = self.read().await;
        assert_eq!(
            reply["id"], "fixture-sync",
            "unexpected frame before sentinel: {reply}"
        );
        assert_eq!(reply["error"]["code"], -32601);
    }

    pub(super) async fn create_session(&mut self, client: &Client, session: &str) {
        let (created, ()) = tokio::join!(client.create_session(std::env::temp_dir()), async {
            let request = self.read().await;
            assert_eq!(request["method"], "session/new");
            self.respond(&request, json!({"sessionId":session})).await;
        },);
        assert!(created.is_ok(), "create the real owner: {created:?}");
    }

    pub(super) async fn start_prompt(
        &mut self,
        client: &Arc<Client>,
        session: &str,
        operation: u64,
    ) -> (Value, tokio::task::JoinHandle<PromptResult>) {
        let session = session.to_owned();
        let client = Arc::clone(client);
        let prompt = tokio::spawn(async move {
            client
                .submit_with_approval_dispatch_for_input(
                    session,
                    InputId::generate(),
                    ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
                        PromptContent::text("test prompt".into()).expect("fixture content"),
                    ])),
                    operation,
                    None,
                )
                .await
        });
        let frame = self.read().await;
        assert_eq!(frame["method"], "session/prompt");
        (frame, prompt)
    }
}

pub(super) async fn connect(policy: Arc<Policy>) -> (Arc<Client>, Peer) {
    let (io, peer) = tokio::io::duplex(65_536);
    let (reader, writer) = tokio::io::split(peer);
    let (deliver_peer, receive_peer) = oneshot::channel();
    let agent = tokio::spawn(async move {
        let mut peer = Peer {
            lines: BufReader::new(reader).lines(),
            writer,
        };
        let request = peer.read().await;
        assert_eq!(request["method"], "initialize");
        peer.respond(
            &request,
            json!({"protocolVersion":1,"agentCapabilities":{},"authMethods":[{"id":"cursor_login","name":"Cursor login"}]}),
        )
        .await;
        for (method, result) in [
            ("authenticate", json!({})),
            ("cursor/list_available_models", json!({"models":[]})),
        ] {
            let request = peer.read().await;
            assert_eq!(request["method"], method);
            peer.respond(&request, result).await;
        }
        assert!(deliver_peer.send(peer).is_ok());
        std::future::pending::<()>().await;
    });
    let client = Arc::new(
        Client::initialize_in_process(
            io,
            agent,
            policy.clone(),
            Arc::new(DiscardingSink),
            Arc::new(acp_provider_adapters::CursorAcpBehavior),
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        )
        .await
        .expect("initialize real ACP connection"),
    );
    assert!(policy.client.set(Arc::downgrade(&client)).is_ok());
    let peer = receive_peer.await.expect("the initialized raw peer");
    (client, peer)
}

struct DiscardingSink;

impl SessionEventSink for DiscardingSink {
    fn publish_skill_view(&self, _session: &str, _view: SkillView) -> Result<(), EventSinkClosed> {
        Ok(())
    }
    fn begin_history_replay(&self, _session: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn publish(&self, _session: &str, _event: SessionEvent) -> Result<(), EventSinkClosed> {
        Ok(())
    }
}
