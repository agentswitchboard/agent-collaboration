use codex_app_server_harness::{
    AppServerLiveness, ByteStream, CodexAppServerHarnessProvider, CodexServer, CodexServerLookup,
    CodexServerRequest, ConnectFuture, ConnectionInputs, CreationClaim, EmptyClaim, LookupFuture,
    SocketConnector,
};
use provider_session_machines::harness_lifecycle::{
    SessionHarnessPayloads, SessionLifecycleFact, SessionLifecyclePort,
};
use session_event_model::{
    ApprovalRequest, CanonicalRequestPayloads, ProviderAuthStatus, QuestionRequest,
    QuestionResponse, managed_interaction_refusal::ManagedInteractionRefusal,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use switchboard_harness_contracts::{
    AcceptedRunSettings, ActivationSetup, ApprovalContext, ApprovalPortOutcome,
    AuthorizationTarget, CallbackAdmission, ConnectionEpoch, CreateAttempt, CreateRegistration,
    CreatedSetupFact, Decision, DispatchAuthorization, DispatchResult, EventPort, EventRefusal,
    EventSendFuture, ExactTurn, HarnessContent, HarnessOwnerEvents, HarnessProvider, InputId,
    LifecycleReply, OpenRequest, OpenSetup, OpeningFact, OwnerAddress, OwnerHarnessBinding,
    OwnerIncarnation, PromptContent, PromptText, RequestCancellation, RequestCancellationSignal,
    RequestFuture, RequestPolicy, RequestedProviderSettings, ReservedReply, SessionGeneration,
    SessionWorkRoots, StopRequestsCause, TransportRun, TurnId, TurnMembership, WireOutcome,
    WorkReply,
};
use tokio::sync::oneshot;
use tokio_util::task::TaskTracker;
use uuid::Uuid;

type Payload = CanonicalRequestPayloads<(), u64>;
pub type Provider = CodexAppServerHarnessProvider<Payload>;
pub struct Policy;
impl RequestPolicy<Payload> for Policy {
    fn decide_approval(
        &self,
        _: ApprovalContext<()>,
        _: ApprovalRequest,
        _: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        Box::pin(async { Decision::Answer(ApprovalPortOutcome::Cancelled) })
    }
    fn decide_question(
        &self,
        _: ApprovalContext<()>,
        _: QuestionRequest,
        _: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        Box::pin(async { Decision::Answer(QuestionResponse::Cancelled) })
    }
    fn operation_id(&self, _: &()) -> u64 {
        1
    }
    fn binding_retirement(&self, _: &()) -> Arc<dyn RequestCancellationSignal> {
        switchboard_harness_approval_custody::observe_cancellation(
            tokio_util::sync::CancellationToken::new(),
        )
    }
    fn bind_owner_scope(&self, _: &mut (), _: ExactTurn) {}
    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        None
    }
    fn cancel_after_managed_refusal(&self, _: ApprovalContext<()>) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
    fn stop_all(&self, _: (), _: ExactTurn, _: StopRequestsCause) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}
pub struct Events;
impl HarnessOwnerEvents<ProviderAuthStatus> for Events {
    fn report_harness_gone(&self) -> EventSendFuture<'_> {
        Box::pin(async { Err(EventRefusal::Stopped) })
    }
    fn report_connection_auth(&self, _: ProviderAuthStatus) -> CallbackAdmission {
        CallbackAdmission::Admitted
    }
}
impl EventPort<SessionLifecycleFact> for Events {
    fn send<'a>(&'a self, _: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async { Ok(()) })
    }
}
struct Capture<T>(oneshot::Sender<T>);
impl<T: Send> ReservedReply<T> for Capture<T> {
    fn send(self: Box<Self>, value: T) {
        assert!(self.0.send(value).is_ok())
    }
}
pub fn receipt<T: Send + 'static>() -> (LifecycleReply<T>, oneshot::Receiver<T>) {
    let (tx, rx) = oneshot::channel();
    (Box::new(Capture(tx)), rx)
}

struct Endpoint(PathBuf);
impl AppServerLiveness for Events {
    fn is_alive(&self) -> bool {
        true
    }
}
impl CodexServerLookup for Endpoint {
    fn server_for(&self, request: CodexServerRequest) -> LookupFuture<'_> {
        let claim: Option<Box<dyn CreationClaim>> = match request {
            CodexServerRequest::Existing(_) => None,
            _ => Some(Box::new(EmptyClaim)),
        };
        Box::pin(async move {
            Ok(CodexServer {
                epoch: id(11),
                socket_path: self.0.clone(),
                liveness: Arc::new(Events),
                claim,
            })
        })
    }
}
pub struct Pipe(pub Mutex<Option<tokio::io::DuplexStream>>);
impl SocketConnector for Pipe {
    fn connect<'a>(&'a self, _: &'a Path) -> ConnectFuture<'a> {
        Box::pin(async move {
            let stream: Box<dyn ByteStream> = Box::new(self.0.lock().unwrap().take().unwrap());
            Ok(stream)
        })
    }
}
pub fn id(n: u64) -> Uuid {
    Uuid::from_u128(0x01900000000070008000000000000000_u128 | u128::from(n))
}
pub fn provider(
    connector: Arc<dyn SocketConnector>,
    socket: PathBuf,
    clock: Arc<dyn router_clock::RuntimeClock>,
    tasks: TaskTracker,
) -> Provider {
    scoped_provider(connector, socket, clock, tasks, None)
}
pub fn scoped_provider(
    connector: Arc<dyn SocketConnector>,
    socket: PathBuf,
    clock: Arc<dyn router_clock::RuntimeClock>,
    tasks: TaskTracker,
    scope: Option<codex_app_server_harness::CodexScope>,
) -> Provider {
    routed_provider(
        connector,
        Arc::new(Endpoint(socket)),
        clock,
        tasks,
        scope,
        None,
    )
}
pub fn routed_provider(
    connector: Arc<dyn SocketConnector>,
    lookup: Arc<dyn CodexServerLookup>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    tasks: TaskTracker,
    scope: Option<codex_app_server_harness::CodexScope>,
    bridge: Option<codex_app_server_harness::SessionMcpServer>,
) -> Provider {
    let next = AtomicU64::new(20);
    Provider::new(
        ConnectionInputs {
            thread_configurator: None,
            legacy_turn_owned: None,
            lookup,
            connector,
            clock,
            next_id: Arc::new(move || id(next.fetch_add(1, Ordering::Relaxed))),
            workspace: Some(id(1).to_string().parse().unwrap()),
            person: Some(id(2).to_string().parse().unwrap()),
            mcp_servers: bridge.into_iter().collect(),
        },
        Arc::new(Policy),
        Arc::new(move |_| scope.clone()),
        tasks,
    )
}

pub async fn prompt(provider: &Provider, cwd: PathBuf) {
    let owner = OwnerAddress {
        incarnation: OwnerIncarnation(id(3)),
        connection_epoch: ConnectionEpoch(id(4)),
    };
    let mut binding: Box<dyn OwnerHarnessBinding<SessionHarnessPayloads<()>>> =
        provider.bind(owner, Arc::new(Events));
    let attempt = CreateAttempt(id(5));
    let events: SessionLifecyclePort = Arc::new(Events);
    let (reply, created) = receipt();
    binding
        .open(
            OpenRequest::Create {
                owner,
                attempt,
                registration: CreateRegistration::Standalone,
                setup: OpenSetup {
                    requested_access: None,
                    cwd,
                    work_roots: SessionWorkRoots::default(),
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                requested: RequestedProviderSettings::default(),
            },
            reply,
            events.clone(),
            Box::pin(std::future::pending()),
        )
        .unwrap();
    assert!(
        matches!(created.await.unwrap(),OpeningFact::Created{attempt:observed,..} if observed==attempt)
    );
    let (reply, configured) = receipt();
    binding
        .configure_created(attempt, reply, Box::pin(std::future::pending()))
        .unwrap();
    let CreatedSetupFact::Configured { report, .. } = configured.await.unwrap() else {
        panic!("create setup failed")
    };
    assert!(report.setup.capabilities.queue.is_none());
    let accepted = AcceptedRunSettings {
        catalogue: report.catalogue,
        router_auto_requested: false,
    };
    let generation = SessionGeneration::from_number(1);
    binding
        .activate(
            ActivationSetup::Created {
                attempt,
                generation,
            },
            accepted,
            events,
            Box::pin(std::future::pending()),
        )
        .unwrap();
    let turn = TurnId(id(6));
    binding.set_scope(TurnMembership::Provisional {
        run: generation,
        turn,
    });
    let lease = binding
        .install_approval_lease_before_offer(
            ExactTurn {
                run: TransportRun {
                    incarnation: owner.incarnation,
                    generation,
                },
                turn,
            },
            (),
        )
        .unwrap();
    let auth = DispatchAuthorization {
        incarnation: owner.incarnation,
        run: generation,
        input_id: InputId::new(id(7).to_string()).unwrap(),
        authorization_seq: 1,
        target: AuthorizationTarget::NewTurn,
    };
    let (reply, finished) = receipt();
    binding
        .offer_prompt(
            auth.clone(),
            turn,
            HarnessContent::Input(&[PromptContent::Text {
                text: PromptText::try_new("M5C-contract".into()).unwrap(),
            }]),
            reply,
        )
        .unwrap();
    let mut calls = 0;
    assert_eq!(
        binding.hand_over(&auth, &mut || {
            calls += 1;
            true
        }),
        Ok(DispatchResult::Taken(auth.clone()))
    );
    assert_eq!(
        binding.hand_over(&auth, &mut || {
            calls += 1;
            true
        }),
        Ok(DispatchResult::AlreadyTaken(auth.clone()))
    );
    assert_eq!(calls, 1);
    let WorkReply::Dispatch(DispatchResult::PromptFinished {
        authorization,
        outcome: WireOutcome::Confirmed(done),
    }) = finished.await.unwrap()
    else {
        panic!("no prompt completion")
    };
    assert_eq!(authorization, auth);
    assert_eq!(done.response, "M5C-reply");
    drop(lease);
    binding.retire(generation);
}
