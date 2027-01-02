//! A socket per connection. Each scenario drives both ends by messages and clock registrations.
use super::fixture::{id, receipt, routed_provider};
use codex_app_server_harness::{
    ByteStream, CodexApprovalHarness, CodexScope, CodexServer, CodexServerLookup,
    CodexServerRequest, ConnectFuture, CreationClaim, LookupFuture, SocketConnector,
};
use futures_util::{SinkExt, StreamExt};
use provider_session_machines::harness_lifecycle::{SessionHarnessPayloads, SessionLifecycleFact};
use router_clock::{ClockNow, ManualClock};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, ApprovalHarnessPort, MacWaitEnded, ProviderAskEnding,
    ReplyHandleUnavailable, ReplyHandoverKind, ReplyKind, ReplySubmissionKind, WaitingRequestId,
    approval_value_builders,
};
use switchboard_harness_contracts::*;
use tokio::{
    io::DuplexStream,
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::task::TaskTracker;

use session_event_model::ProviderAuthStatus;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
struct ChildState {
    dead: AtomicBool,
    reported: tokio::sync::Notify,
}
impl codex_app_server_harness::AppServerLiveness for ChildState {
    fn is_alive(&self) -> bool {
        !self.dead.load(Ordering::Acquire)
    }
}
impl HarnessOwnerEvents<ProviderAuthStatus> for ChildState {
    fn report_harness_gone(&self) -> EventSendFuture<'_> {
        Box::pin(async {
            self.reported.notify_one();
            Ok(())
        })
    }
    fn report_connection_auth(&self, _: ProviderAuthStatus) -> CallbackAdmission {
        CallbackAdmission::Admitted
    }
}
#[derive(Default)]
struct Claims {
    settled: AtomicU64,
    dropped: AtomicU64,
}
struct RecordingClaim(Arc<Claims>);
impl CreationClaim for RecordingClaim {
    fn settle(self: Box<Self>, session: &HarnessSessionId) {
        assert_eq!(session.0, thread());
        self.0.settled.fetch_add(1, Ordering::Release);
    }
}
impl Drop for RecordingClaim {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::Release);
    }
}
#[derive(Default)]
struct ServerRoute {
    claims: Arc<Claims>,
    child: Arc<ChildState>,
    epoch: AtomicU64,
    address: AtomicU64,
}
impl CodexServerLookup for ServerRoute {
    fn server_for(&self, request: CodexServerRequest) -> LookupFuture<'_> {
        Box::pin(async move {
            let claim: Option<Box<dyn CreationClaim>> = match request {
                CodexServerRequest::Existing(_) => None,
                CodexServerRequest::New { .. } | CodexServerRequest::Fork { .. } => {
                    Some(Box::new(RecordingClaim(self.claims.clone())))
                }
            };
            Ok(CodexServer {
                epoch: id(500 + self.epoch.load(Ordering::Acquire)),
                socket_path: self.address.load(Ordering::Acquire).to_string().into(),
                claim,
                liveness: self.child.clone(),
            })
        })
    }
}
struct Sockets(mpsc::UnboundedSender<DuplexStream>);
impl SocketConnector for Sockets {
    fn connect<'a>(&'a self, _: &'a Path) -> ConnectFuture<'a> {
        let (client, server) = tokio::io::duplex(512);
        self.0.send(server).unwrap();
        Box::pin(async move {
            let stream: Box<dyn ByteStream> = Box::new(client);
            Ok(stream)
        })
    }
}
type EventPause = Arc<std::sync::Mutex<Option<oneshot::Receiver<()>>>>;
struct Observations {
    ordinary: mpsc::UnboundedSender<SessionLifecycleFact>,
    skills: mpsc::UnboundedSender<SessionLifecycleFact>,
    pause: EventPause,
}
impl EventPort<SessionLifecycleFact> for Observations {
    fn send<'a>(&'a self, event: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async move {
            if matches!(event, LifecycleFact::SkillView { .. }) {
                return self.skills.send(event).map_err(|_| EventRefusal::Stopped);
            }
            let release = self.pause.lock().unwrap().take();
            self.ordinary
                .send(event)
                .map_err(|_| EventRefusal::Stopped)?;
            if let Some(release) = release {
                release.await.map_err(|_| EventRefusal::Stopped)?;
            }
            Ok(())
        })
    }
}
struct Custody {
    harness: std::sync::Weak<CodexApprovalHarness>,
    admitted: mpsc::UnboundedSender<ApprovalAsk>,
    ended: mpsc::UnboundedSender<MacWaitEnded>,
}
impl ApprovalCustodyPort for Custody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.admitted.send(ask).unwrap()
    }
    fn wait_ended(&self, end: MacWaitEnded) {
        let (wait, cause) = end.into_parts();
        if let Some(harness) = self.harness.upgrade() {
            let (_, builder, _) = approval_value_builders();
            harness.revoke_wait_binding(builder.revoke_wait_binding(wait.clone()));
        }
        let _sent = self
            .ended
            .send(approval_value_builders().0.wait_ended(wait, cause));
    }
    fn reply_handle_unavailable(&self, unavailable: ReplyHandleUnavailable) {
        if let Some(harness) = self.harness.upgrade() {
            let (_, builder, _) = approval_value_builders();
            harness.revoke_wait_binding(
                builder.revoke_wait_binding(unavailable.into_waiting_request()),
            );
        }
    }
}
pub struct Rig {
    route: Arc<ServerRoute>,
    pause: EventPause,
    pub binding: Box<dyn OwnerHarnessBinding<SessionHarnessPayloads<()>>>,
    pub clock: Arc<ManualClock>,
    links: mpsc::UnboundedReceiver<DuplexStream>,
    pub observations: mpsc::UnboundedReceiver<SessionLifecycleFact>,
    pub skills: mpsc::UnboundedReceiver<SessionLifecycleFact>,
    pub admitted: mpsc::UnboundedReceiver<ApprovalAsk>,
    pub ended: mpsc::UnboundedReceiver<MacWaitEnded>,
    harness: Arc<CodexApprovalHarness>,
    tasks: TaskTracker,
    lease: Option<Box<dyn ApprovalLease>>,
}
pub fn owner() -> OwnerAddress {
    OwnerAddress {
        incarnation: OwnerIncarnation(id(1)),
        connection_epoch: ConnectionEpoch(id(2)),
    }
}
pub fn generation() -> SessionGeneration {
    SessionGeneration::from_number(1)
}
fn setup() -> OpenSetup {
    OpenSetup {
        requested_access: None,
        cwd: "/fixture".into(),
        work_roots: SessionWorkRoots::default(),
        scratch_folder: None,
        mcp_session_auth: None,
    }
}
pub fn auth(n: u64, target: AuthorizationTarget) -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: owner().incarnation,
        run: generation(),
        input_id: InputId::new(id(100 + n).to_string()).unwrap(),
        authorization_seq: 1,
        target,
    }
}
pub fn thread() -> String {
    id(8).to_string()
}
pub fn native() -> String {
    id(9).to_string()
}
pub fn command() -> Value {
    json!({"id":0,"method":"item/commandExecution/requestApproval","params":{"kind":"command","itemId":"item","threadId":thread(),"turnId":native(),"command":"echo fixture","startedAtMs":1,"cwd":"/fixture"}})
}
pub fn completion() -> Value {
    json!({"method":"turn/completed","params":{"threadId":thread(),"turn":{"id":native(),"status":"completed","items":[]}}})
}
pub fn active() -> Value {
    json!({"id":native(),"status":"inProgress","items":[]})
}
pub fn turn() -> TurnId {
    TurnId(id(6))
}
pub struct Peer(WebSocketStream<DuplexStream>);
impl Peer {
    pub async fn cut_during_reply(mut self) {
        use tokio::io::AsyncReadExt;
        let first = self.0.get_mut().read_u8().await.unwrap();
        assert_eq!(first, 0x81, "text frame started");
        // Discard the rest before the 512-byte transport can flush the response.
    }
    pub async fn send(&mut self, frame: Value) {
        self.0
            .send(Message::Text(frame.to_string().into()))
            .await
            .unwrap()
    }
    pub async fn receive(&mut self) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }
    pub async fn read(&mut self, method: &str) -> Value {
        let call = self.receive().await;
        assert_eq!(call["method"], method, "{call}");
        call
    }
    pub async fn answer(&mut self, method: &str, result: Value) -> Value {
        let request = self.read(method).await;
        self.send(json!({"id":request["id"],"result":result})).await;
        request["params"].clone()
    }
    pub async fn resume_with_request(&mut self, request: Value) {
        let call = self.read("thread/resume").await;
        // Queue both frames before flushing so the reader cannot install a lease first.
        self.0
            .feed(Message::Text(request.to_string().into()))
            .await
            .unwrap();
        self.send(json!({"id":call["id"],"result":{"thread":{"id":thread(),"turns":[]}}}))
            .await;
    }
    pub async fn resume(&mut self) {
        let params = self
            .answer(
                "thread/resume",
                json!({"thread":{"id":thread(),"turns":[]}}),
            )
            .await;
        assert_eq!(params["excludeTurns"], true);
        assert_eq!(params["threadId"], thread())
    }
    pub async fn history(&mut self, turns: Vec<Value>, items: Vec<Value>) {
        for (method, data) in [("thread/turns/list", turns), ("thread/items/list", items)] {
            let params = self
                .answer(method, json!({"data":data,"nextCursor":null}))
                .await;
            assert_eq!(params["sortDirection"], "desc");
        }
    }
    pub async fn fence(&mut self) {
        self.send(json!({"method":"unknown/request","id":"marker","params":{"threadId":thread()}}))
            .await;
        let answer = self.receive().await;
        assert_eq!(answer["id"], "marker");
        assert_eq!(answer["error"]["code"], -32601);
    }
}
impl Rig {
    pub fn new() -> Self {
        Self::with_connector(None)
    }
    pub fn with_connector(transport: Option<Arc<dyn SocketConnector>>) -> Self {
        Self::with_endpoint(transport, None)
    }
    pub fn with_endpoint(
        transport: Option<Arc<dyn SocketConnector>>,
        bridge: Option<codex_app_server_harness::SessionMcpServer>,
    ) -> Self {
        let (tx, links) = mpsc::unbounded_channel();
        let (admit, admitted) = mpsc::unbounded_channel();
        let (end, ended) = mpsc::unbounded_channel();
        let (values, _, bindings) = approval_value_builders();
        let harness = Arc::new(CodexApprovalHarness::new(Arc::new(values)));
        let binding = bindings.allocate_session_binding(id(7).to_string().parse().unwrap());
        let scope = CodexScope {
            owner: owner().incarnation,
            harness: harness.clone(),
            custody: Arc::new(Custody {
                harness: Arc::downgrade(&harness),
                admitted: admit,
                ended: end,
            }),
            binding: Arc::new(move |_| Some(binding.clone())),
        };
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
        let tasks = TaskTracker::new();
        let route = Arc::new(ServerRoute::default());
        let provider = routed_provider(
            transport.unwrap_or_else(|| Arc::new(Sockets(tx))),
            route.clone(),
            clock.clone(),
            tasks.clone(),
            Some(scope),
            bridge,
        );
        let binding = provider.bind(owner(), route.child.clone());
        let (_, observations) = mpsc::unbounded_channel();
        let (_, skills) = mpsc::unbounded_channel();
        Self {
            binding,
            pause: Arc::default(),
            route,
            clock,
            links,
            observations,
            skills,
            admitted,
            ended,
            harness,
            tasks,
            lease: None,
        }
    }
    fn events(&mut self) -> Arc<Observations> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.observations = rx;
        let (skills, rx) = mpsc::unbounded_channel();
        self.skills = rx;
        Arc::new(Observations {
            ordinary: tx,
            skills,
            pause: self.pause.clone(),
        })
    }
    pub fn hold_next_event(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.pause.lock().unwrap() = Some(rx);
        tx
    }
    pub fn open(&mut self, restore: bool) -> oneshot::Receiver<OpeningFact> {
        self.open_with_auth(restore, None)
    }
    pub fn open_with_auth(
        &mut self,
        restore: bool,
        auth: Option<McpSessionAuth>,
    ) -> oneshot::Receiver<OpeningFact> {
        let mut setup = setup();
        setup.mcp_session_auth = auth;
        let request = if restore {
            OpenRequest::Restore {
                recreate_if_empty: false,
                owner: owner(),
                run: RunAttempt {
                    generation: generation(),
                    attempt: LoadAttempt(id(4)),
                },
                session: HarnessSessionId(thread()),
                via: RestoreVia::Load,
                setup,
                requested_mode: None,
                requested_model: None,
                requested_effort: None,
            }
        } else {
            OpenRequest::Create {
                owner: owner(),
                attempt: CreateAttempt(id(5)),
                registration: CreateRegistration::Standalone,
                setup,
                requested: Default::default(),
            }
        };
        self.submit_open(request).unwrap()
    }
    pub fn submit_open(
        &mut self,
        request: OpenRequest,
    ) -> Result<oneshot::Receiver<OpeningFact>, LifecycleRefusal> {
        let events = self.events();
        let (reply, received) = receipt();
        self.binding
            .open(request, reply, events, Box::pin(std::future::pending()))?;
        Ok(received)
    }
    pub async fn accept_socket(&mut self) -> Peer {
        let stream = self.links.recv().await.unwrap();
        let mut peer = Peer(tokio_tungstenite::accept_async(stream).await.unwrap());
        peer.answer("initialize", json!({})).await;
        peer.read("initialized").await;
        peer
    }
    pub fn restart(&self) {
        self.route.epoch.fetch_add(1, Ordering::Release);
    }
    pub fn migrate(&self) {
        self.route.address.fetch_add(1, Ordering::Release);
    }
    pub async fn lose_child_during_backoff(&self) {
        let step = Duration::from_millis(100);
        self.clock
            .not_due_check_now(self.clock.monotonic_now().after(step))
            .await;
        self.route.child.dead.store(true, Ordering::Release);
        self.clock.advance(step).unwrap();
        self.route.child.reported.notified().await;
    }
    pub async fn reconnect(&mut self) -> Peer {
        self.advance_reconnect().await;
        let mut peer = self.accept_socket().await;
        peer.resume().await;
        peer
    }
    pub async fn advance_reconnect(&self) {
        let step = Duration::from_millis(100);
        self.clock
            .not_due_check_now(self.clock.monotonic_now().after(step))
            .await;
        self.clock.advance(step).unwrap();
    }
    pub async fn activate(&mut self, peer: &mut Peer, setup: ActivationSetup) {
        self.activate_binding(setup);
        peer.answer("account/read", json!({"account":null})).await;
        peer.empty_skills().await;
    }
    pub fn activate_binding(&mut self, setup: ActivationSetup) {
        let events = self.events();
        self.binding
            .activate(
                setup,
                AcceptedRunSettings {
                    catalogue: Arc::default(),
                    router_auto_requested: false,
                },
                events,
                Box::pin(std::future::pending()),
            )
            .unwrap();
    }
    pub fn observe_as(&mut self, turn: TurnId) {
        self.binding.set_scope(TurnMembership::ObservedEligible {
            run: generation(),
            turn,
        });
        self.lease = Some(
            self.binding
                .install_approval_lease_for_observed_turn(
                    ExactTurn {
                        run: TransportRun {
                            incarnation: owner().incarnation,
                            generation: generation(),
                        },
                        turn,
                    },
                    (),
                )
                .unwrap(),
        );
    }
    pub fn claim_counts(&self) -> (u64, u64) {
        (
            self.route.claims.settled.load(Ordering::Acquire),
            self.route.claims.dropped.load(Ordering::Acquire),
        )
    }
    pub async fn create(&mut self) -> Peer {
        let (settled, dropped) = self.claim_counts();
        let opened = self.open(false);
        let mut peer = self.accept().await;
        peer.answer("thread/start", json!({"thread":{"id":thread()}}))
            .await;
        let OpeningFact::Created { attempt, .. } = opened.await.unwrap() else {
            panic!("not created")
        };
        let (reply, rx) = receipt();
        self.binding
            .configure_created(attempt, reply, Box::pin(std::future::pending()))
            .unwrap();
        assert!(matches!(
            rx.await.unwrap(),
            CreatedSetupFact::Configured { .. }
        ));
        assert_eq!(self.claim_counts(), (settled, dropped));
        self.activate(
            &mut peer,
            ActivationSetup::Created {
                attempt,
                generation: generation(),
            },
        )
        .await;
        assert_eq!(self.claim_counts(), (settled + 1, dropped + 1));
        peer
    }
    pub fn offer(&mut self, seq: u64, steer: bool) -> oneshot::Receiver<WorkReply> {
        self.offer_with_idle(seq, steer, SteerIdlePolicy::Refuse)
    }
    pub fn offer_with_idle(
        &mut self,
        seq: u64,
        steer: bool,
        idle: SteerIdlePolicy,
    ) -> oneshot::Receiver<WorkReply> {
        let (reply, received) = receipt();
        let content = [PromptContent::Text {
            text: PromptText::try_new(format!("input-{seq}")).unwrap(),
        }];
        let input = HarnessContent::Input(&content);
        let authorization = if steer {
            auth(seq, AuthorizationTarget::ExistingTurn { turn: turn() })
        } else {
            auth(seq, AuthorizationTarget::NewTurn)
        };
        if steer {
            self.binding
                .offer_steer(authorization.clone(), input, idle, reply)
                .unwrap()
        } else {
            self.binding.set_scope(TurnMembership::Provisional {
                run: generation(),
                turn: turn(),
            });
            self.lease = Some(
                self.binding
                    .install_approval_lease_before_offer(
                        ExactTurn {
                            run: TransportRun {
                                incarnation: owner().incarnation,
                                generation: generation(),
                            },
                            turn: turn(),
                        },
                        (),
                    )
                    .unwrap(),
            );
            self.binding
                .offer_prompt(authorization.clone(), turn(), input, reply)
                .unwrap()
        }
        assert_eq!(
            self.binding.hand_over(&authorization, &mut || true),
            Ok(DispatchResult::Taken(authorization))
        );
        received
    }
    pub fn assert_fenced(&self, wait: WaitingRequestId) {
        let (_, builder, _) = approval_value_builders();
        let reply =
            ReplyKind::LocalRefusal(switchboard_approval_ports::LocalApprovalRefusal::WaitNotSaved);
        let outcome = self
            .harness
            .submit_started_reply(builder.started_reply_submission(wait, reply));
        assert_eq!(
            outcome.kind(),
            ReplySubmissionKind::SlotGoneBeforeSubmission
        );
    }
    pub fn approve(&self, wait: WaitingRequestId) {
        use approval_request_protocol::{DecidedBy, HolderEnding, OfferedOptionId};
        let (_, builder, _) = approval_value_builders();
        let kind = ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                answer: OfferedOptionId::new(1).unwrap(),
                by: DecidedBy::Person {
                    person_id: id(2).to_string().parse().unwrap(),
                },
            },
        });
        let result = self
            .harness
            .submit_started_reply(builder.started_reply_submission(wait.clone(), kind));
        // WriteFinished releases the responder even on successful handover.
        self.harness
            .revoke_wait_binding(builder.revoke_wait_binding(wait));
        assert_eq!(
            result.kind(),
            ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
        );
    }
    pub async fn finish(mut self) {
        self.lease.take();
        self.binding.retire(generation());
        drop(self.binding);
        self.tasks.close();
        self.tasks.wait().await;
    }
}
