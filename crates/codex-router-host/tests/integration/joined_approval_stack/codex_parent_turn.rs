//! One scripted Codex server with real parent registration, approval custody and Central decisions.
#![cfg(test)]
#[path = "codex_terminal_race.rs"]
mod terminal_race;
use super::fixture::{JoinedApprovalStack, RefusalPolicy, WirePayloads};
use codex_app_server_harness::{
    CodexAppServerHarnessProvider,
    runtime::{GateLookup, NativeChild, native_inputs},
};
use futures_util::{SinkExt, StreamExt};
use provider_session_machines::harness_lifecycle::{SessionHarnessPayloads, SessionLifecycleFact};
use serde_json::{Value, json};
use session_event_model::ProviderAuthStatus;
use std::sync::Arc;
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, MacWaitEnded, ReplyHandleUnavailable, WaitingRequestId,
};
use switchboard_coordination_ports::approval_tools::{
    AdmittedLocalSession, ApprovalCoordinationPort, ApprovalDecideCall,
    DecideApprovalAsSessionReply, ListApprovalsForSessionReply, OfferedOptionId, ProviderAnswer,
};
use switchboard_harness_contracts::{
    AcceptedRunSettings, ActivationSetup, AuthorizationTarget, CallbackAdmission, ConnectionEpoch,
    DispatchAuthorization, DispatchResult, EventPort, EventRefusal, EventSendFuture, ExactTurn,
    HarnessContent, HarnessOwnerEvents, HarnessProvider, HarnessSessionId, InputId, LifecycleReply,
    LoadAttempt, OpenRequest, OpenSetup, OpeningFact, OwnerAddress, OwnerHarnessBinding,
    PromptContent, PromptText, ReservedReply, RestoreVia, RunAttempt, SessionWorkRoots,
    TurnMembership, WireOutcome, WorkReply,
};
use switchboard_message_system::approval_tool_port::ApprovalCoordinator;
use switchboard_session_registration::{ProviderStartAuthority, WakeSessionProof};
use tokio::{
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

const THREAD: &str = "019f0000-0000-7000-8000-00000000ce21";
const TURN: &str = "019f0000-0000-7000-8000-00000000ce22";
struct Owner;
impl HarnessOwnerEvents<ProviderAuthStatus> for Owner {
    fn report_harness_gone(&self) -> EventSendFuture<'_> {
        Box::pin(async { Err(EventRefusal::Stopped) })
    }
    fn report_connection_auth(&self, _: ProviderAuthStatus) -> CallbackAdmission {
        CallbackAdmission::Admitted
    }
}
impl EventPort<SessionLifecycleFact> for Owner {
    fn send<'a>(&'a self, _: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async { Ok(()) })
    }
}
struct Reply<T>(oneshot::Sender<T>);
impl<T: Send> ReservedReply<T> for Reply<T> {
    fn send(self: Box<Self>, result: T) {
        assert!(self.0.send(result).is_ok());
    }
}
fn reply<T: Send + 'static>() -> (LifecycleReply<T>, oneshot::Receiver<T>) {
    let (tx, rx) = oneshot::channel();
    (Box::new(Reply(tx)), rx)
}
struct Peer(WebSocketStream<UnixStream>);
type WireResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

impl Peer {
    async fn read(&mut self) -> WireResult<Value> {
        let frame = self
            .0
            .next()
            .await
            .ok_or("app-server socket closed before the expected request")??;
        Ok(serde_json::from_str(frame.to_text()?)?)
    }
    async fn send(&mut self, msg: Value) -> WireResult<()> {
        self.0.send(Message::Text(msg.to_string().into())).await?;
        Ok(())
    }
    async fn answer(&mut self, method: &str, result: Value) -> WireResult<()> {
        let call = self.read().await?;
        assert_eq!(call.get("method").and_then(Value::as_str), Some(method));
        let id = call.get("id").ok_or("missing JSON-RPC request id")?;
        self.send(json!({"id":id,"result":result})).await
    }
}

// Observe the opaque local wait ID without substituting for Central custody.
struct ObservedCustody {
    inner: Arc<dyn ApprovalCustodyPort + Send + Sync>,
    admitted: mpsc::UnboundedSender<WaitingRequestId>,
}
impl ApprovalCustodyPort for ObservedCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        let id = ask.waiting_request().clone();
        self.inner.admit_ask(ask);
        self.admitted.send(id).expect("wait observer");
    }
    fn wait_ended(&self, end: MacWaitEnded) {
        self.inner.wait_ended(end);
    }
    fn reply_handle_unavailable(&self, event: ReplyHandleUnavailable) {
        self.inner.reply_handle_unavailable(event);
    }
}

struct ParentTurn<'a> {
    peer: &'a mut Peer,
    listener: &'a UnixListener,
    approvals: &'a ApprovalCoordinator,
    caller: &'a AdmittedLocalSession,
    central: workspace_ids::CentralSessionId,
    harness: Arc<codex_app_server_harness::CodexApprovalHarness>,
    waits: &'a mut mpsc::UnboundedReceiver<WaitingRequestId>,
}

async fn with_parent_turn(exercise: impl AsyncFnOnce(ParentTurn<'_>)) {
    let stack = JoinedApprovalStack::start().await;
    let parent_id = "019f0000-0000-7000-8000-00000000ce20";
    stack.register_session_with_central(parent_id).await;
    let parent = stack.session_ref(parent_id);
    let target = stack.session_ref_for_endpoint("codex-local", THREAD);
    let central = stack
        .register_target_with_authority(
            target.clone(),
            ProviderStartAuthority::Session {
                creator: parent,
                session_kind: collaboration_protocol::RequestedSessionKind::Delegate,
                workspace: None,
            },
            "019f0000-0000-7000-8000-00000000ce23",
        )
        .await;
    let caller =
        AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
            machine_id: stack.enrolled.address.machine_id.as_str().parse().unwrap(),
            session_id: parent_id.parse().unwrap(),
        });
    let approvals = ApprovalCoordinator::new(
        stack.mac.system.central_calls(),
        Arc::new(WakeSessionProof::new(Arc::downgrade(
            &stack._registrar_slot,
        ))),
        stack.clock.clone(),
    );
    let (bindings, endpoint) =
        JoinedApprovalStack::build_endpoint_bindings(&stack.core, stack.clock.clone());
    bindings.bind_session(&target, THREAD.to_owned());
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let socket = root.path().join("app");
    let listener = UnixListener::bind(&socket).unwrap();
    let lookup = GateLookup(move || {
        Some(NativeChild {
            socket_path: socket.clone(),
            epoch: "019f0000-0000-7000-8000-00000000ce24".parse().unwrap(),
            retirement: CancellationToken::new(),
        })
    });
    let inputs = native_inputs(
        Arc::new(lookup),
        Arc::new(|_, _| false),
        stack.clock.clone(),
        std::iter::empty(),
    );
    let tasks = TaskTracker::new();
    let mut attachment = stack.core.codex_harness.clone();
    let harness = attachment.harness.clone();
    let (admitted, mut waits) = mpsc::unbounded_channel();
    attachment.custody = Arc::new(ObservedCustody {
        inner: attachment.custody,
        admitted,
    });
    let provider = CodexAppServerHarnessProvider::<WirePayloads>::new(
        inputs,
        Arc::new(RefusalPolicy),
        Arc::new(move |owner| {
            let endpoint = endpoint.clone();
            Some(attachment.scope(
                owner,
                Arc::new(move |id| endpoint.local_session_binding(id)),
            ))
        }),
        tasks.clone(),
    );
    let owner = OwnerAddress {
        incarnation: stack.run.incarnation,
        connection_epoch: ConnectionEpoch("019f0000-0000-7000-8000-00000000ce25".parse().unwrap()),
    };
    let mut binding: Box<dyn OwnerHarnessBinding<SessionHarnessPayloads<u64>>> =
        provider.bind(owner, Arc::new(Owner));
    let run = RunAttempt {
        generation: stack.run.generation,
        attempt: LoadAttempt("019f0000-0000-7000-8000-00000000ce26".parse().unwrap()),
    };
    let (opened, opening) = reply();
    binding
        .open(
            OpenRequest::Restore {
                recreate_if_empty: false,
                owner,
                run,
                session: HarnessSessionId(THREAD.into()),
                via: RestoreVia::Load,
                setup: OpenSetup {
                    requested_access: None,
                    cwd: root.path().to_path_buf(),
                    work_roots: SessionWorkRoots::default(),
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                requested_mode: None,
                requested_model: None,
                requested_effort: None,
            },
            opened,
            Arc::new(Owner),
            Box::pin(std::future::pending()),
        )
        .unwrap();
    let mut peer = Peer(
        tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap(),
    );
    peer.answer("initialize", json!({}))
        .await
        .expect("answer Codex frame");
    assert_eq!(
        peer.read().await.expect("read Codex frame")["method"],
        "initialized"
    );
    peer.answer("model/list",json!({"data":[{"id":"fixture","model":"fixture","description":"Fixture","hidden":false,
         "displayName":"Fixture","isDefault":true,
        "inputModalities":["text","image"],"defaultReasoningEffort":"low",
        "supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Low"},
                                      {"reasoningEffort":"high","description":"High"}]}],"nextCursor":null})).await.expect("answer Codex model list");
    peer.answer(
        "collaborationMode/list",
        json!({"data":[{"mode":"default","name":"Default"},{"mode":"plan","name":"Plan"}]}),
    )
    .await
    .expect("answer Codex collaboration modes");
    peer.answer("thread/resume", json!({"thread":{"id":THREAD}}))
        .await
        .expect("answer Codex frame");
    for method in ["thread/turns/list", "thread/items/list"] {
        peer.answer(method, json!({"data":[],"nextCursor":null}))
            .await
            .expect("answer Codex frame");
    }
    assert!(matches!(
        opening.await.unwrap(),
        OpeningFact::Restored { .. }
    ));
    binding
        .activate(
            ActivationSetup::Restored(run),
            AcceptedRunSettings {
                catalogue: Arc::default(),
                router_auto_requested: false,
            },
            Arc::new(Owner),
            Box::pin(std::future::pending()),
        )
        .unwrap();
    peer.answer("account/read", json!({"account":null}))
        .await
        .expect("answer Codex frame");
    peer.answer("skills/list", json!({"data":[]}))
        .await
        .expect("answer Codex skill discovery");
    binding.set_scope(TurnMembership::Provisional {
        run: run.generation,
        turn: stack.turn,
    });
    let lease = binding
        .install_approval_lease_before_offer(
            ExactTurn {
                run: stack.run,
                turn: stack.turn,
            },
            1,
        )
        .unwrap();
    let auth = DispatchAuthorization {
        incarnation: owner.incarnation,
        run: run.generation,
        input_id: InputId::new("019f0000-0000-7000-8000-00000000ce27").unwrap(),
        authorization_seq: 1,
        target: AuthorizationTarget::NewTurn,
    };
    let (done, finished) = reply();
    binding
        .offer_prompt(
            auth.clone(),
            stack.turn,
            HarnessContent::Input(&[PromptContent::Text {
                text: PromptText::try_new("send and continue".into()).unwrap(),
            }]),
            done,
        )
        .unwrap();
    assert_eq!(
        binding.hand_over(&auth, &mut || true),
        Ok(DispatchResult::Taken(auth.clone()))
    );
    peer.answer(
        "turn/start",
        json!({"turn":{"id":TURN,"status":"inProgress","items":[]}}),
    )
    .await
    .expect("answer Codex frame");
    exercise(ParentTurn {
        peer: &mut peer,
        listener: &listener,
        approvals: &approvals,
        caller: &caller,
        central,
        harness,
        waits: &mut waits,
    })
    .await;
    peer.send(json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,"item":{"type":"agentMessage","id":"final","text":"continued"}}})).await.expect("send Codex frame");
    peer.send(json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed","items":[]}}})).await.expect("send Codex frame");
    assert!(
        matches!(finished.await.unwrap(),WorkReply::Dispatch(DispatchResult::PromptFinished{authorization,outcome:WireOutcome::Confirmed(completion)}) if authorization==auth && completion.response=="continued")
    );
    drop(lease);
    binding.retire(run.generation);
    drop(binding);
    tasks.close();
    tasks.wait().await;
    drop(approvals);
    drop(bindings);
    stack.close().await;
}

#[tokio::test]
async fn codex_parent_approves_message_send_and_escalation_in_one_turn() {
    with_parent_turn(async |turn| {
        let ParentTurn { peer, approvals, caller, central, .. } = turn;
        let mut previous = None;
        for (callback, expected, operation) in [
            (
                json!({"id":1,"method":"mcpServer/elicitation/request","params":{"threadId":THREAD,"turnId":TURN,"mode":"form","serverName":"router-coordination","message":"Send a message","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"message_send"}}}),
                json!({"id":1,"result":{"action":"accept"}}),
                "019f0000-0000-7000-8000-00000000ce28",
            ),
            (
                json!({"id":2,"method":"item/commandExecution/requestApproval","params":{"threadId":THREAD,"turnId":TURN,"itemId":"command","command":"echo continued","cwd":"/fixture","reason":"require_escalated","startedAtMs":1,"availableDecisions":["accept","decline"]}}),
                json!({"id":2,"result":{"decision":"accept"}}),
                "019f0000-0000-7000-8000-00000000ce29",
            ),
        ] {
            peer.send(callback).await.expect("send Codex frame");
            let mut found = None;
            for _ in 0..256 {
                let ListApprovalsForSessionReply::Page { items, .. } =
                    approvals.list(caller, None).await.unwrap();
                if let Some(item) = items
                    .into_iter()
                    .find(|row| row.session_id == central && Some(&row.request_id) != previous.as_ref())
                {
                    found = Some(item.request_id);
                    break;
                }
                tokio::task::yield_now().await;
            }
            let request = found.expect("parent should see the child request");
            let decision = approvals
                .decide(
                    caller,
                    ApprovalDecideCall {
                        request_id: request.clone(),
                        operation_id: operation.parse().unwrap(),
                        answer: ProviderAnswer::Approval {
                            option_id: OfferedOptionId::new(1).unwrap(),
                        },
                    },
                )
                .await
                .unwrap();
            assert!(matches!(
                decision,
                DecideApprovalAsSessionReply::SavedDecision { .. }
            ));
            assert_eq!(peer.read().await.expect("read Codex frame"), expected);
            peer.send(json!({"method":"serverRequest/resolved","params":{"threadId":THREAD,"requestId":expected["id"]}})).await.expect("send Codex frame");
            previous = Some(request);
        }
    }).await;
}
