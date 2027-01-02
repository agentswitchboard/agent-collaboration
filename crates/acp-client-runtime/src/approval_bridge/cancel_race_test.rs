//! Deterministic barrier proof for REV-02: concurrent `begin_cancel` vs `admit_translated_ask`
//! while a callback already holds `PermissionResponseGuard` never hangs `OwnerApprovalDrain`.

use crate::approval_turn_cancellation::{AcpApprovalConnection, AcpResponseTracking};
use std::sync::{Arc, Mutex};

use agent_client_protocol::{
    Agent, Client, ConnectionTo, Dispatch, Handled, Responder,
    schema::v1::{RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse},
};
use futures_util::FutureExt as _;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{AuthorizationTarget, DispatchAuthorization, OwnerIncarnation},
    session_turn_machine::TurnId,
};
use router_clock::ManualClock;
use serde_json::json;
use session_event_model::{
    ApprovalRequest, QuestionRequest, QuestionResponse,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, MacWaitEnded, ReplyHandleUnavailable, WaitingRequestId,
    approval_value_builders,
};
use switchboard_harness_contracts::{
    ApprovalContext, ApprovalPortOutcome, Decision, ExactTurn, RequestCancellation,
    RequestCancellationSignal, RequestFuture, RequestPolicy, RequestPolicyPayloads,
    StopRequestsCause, TransportRun,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use workspace_ids::RequestId;

use crate::{
    approval_bridge::{
        AcpApprovalCustodyAttachment, AcpApprovalHarness, AdmitTranslatedAskError,
        AdmittedAskScope, PendingAgentResponder, translate_permission_request,
    },
    approval_turn_cancellation::OwnerApprovalBindings,
    provider_callback_claims::ProviderCallbackClaims,
};

#[derive(Default)]
struct RecordingCustody {
    admitted: Mutex<Vec<WaitingRequestId>>,
    ended: Mutex<Vec<WaitingRequestId>>,
}

impl ApprovalCustodyPort for RecordingCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.admitted
            .lock()
            .expect("lock")
            .push(ask.waiting_request().clone());
    }

    fn wait_ended(&self, event: MacWaitEnded) {
        let (waiting_request, _cause) = event.into_parts();
        self.ended.lock().expect("lock").push(waiting_request);
    }

    fn reply_handle_unavailable(&self, _observation: ReplyHandleUnavailable) {}
}

struct RacePayloads;

impl RequestPolicyPayloads for RacePayloads {
    type Context = u64;
    type OperationId = u64;
    type ApprovalRequest = ApprovalRequest;
    type QuestionRequest = QuestionRequest;
    type QuestionResponse = QuestionResponse;
    type ManagedRefusal = ManagedInteractionRefusal;
}

struct LiveSignal;

impl RequestCancellationSignal for LiveSignal {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

struct NoopPolicy;

impl RequestPolicy<RacePayloads> for NoopPolicy {
    fn decide_approval(
        &self,
        _context: ApprovalContext<u64>,
        _request: ApprovalRequest,
        _cancellation: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        Box::pin(async { Decision::Answer(ApprovalPortOutcome::Cancelled) })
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

    fn stop_all(
        &self,
        _context: u64,
        _turn: ExactTurn,
        _cause: StopRequestsCause,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }

    fn bind_owner_scope(&self, _context: &mut u64, _turn: ExactTurn) {}

    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        None
    }

    fn cancel_after_managed_refusal(
        &self,
        _context: ApprovalContext<u64>,
    ) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn setup_race_bindings(
    session: &str,
    binding_nonce: &str,
    custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
) -> (
    OwnerApprovalBindings<RacePayloads>,
    crate::approval_bridge::ConnectionApprovalScope,
    Arc<ProviderCallbackClaims>,
) {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let (harness_values, _custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let attachment =
        AcpApprovalCustodyAttachment::new(custody, harness, harness_values, clock.clone());
    let nonce: RequestId = binding_nonce.parse().expect("nonce");
    attachment.register_local_session_binding(
        session.to_owned(),
        owner_values.allocate_session_binding(nonce),
    );
    let claims = Arc::new(ProviderCallbackClaims::new(clock));
    let bindings = OwnerApprovalBindings::<RacePayloads>::new(
        Arc::default(),
        Arc::new(NoopPolicy),
        CancellationToken::new(),
    );
    bindings.attach_approval_custody(
        attachment,
        crate::approval_bridge::NoAnswerCarriers::of(&crate::test_behavior::TestProviderBehavior),
    );
    let scope = bindings.approval_custody().expect("attached scope");
    (bindings, scope, claims)
}

#[tokio::test]
async fn begin_cancel_while_callback_holds_response_guard_atomically_rejects_late_admission() {
    let session = "session-cancel-race";
    let custody = Arc::new(RecordingCustody::default());
    let (bindings, scope, claims) = setup_race_bindings(
        session,
        "01900000-0000-7000-8000-00000000c001",
        custody.clone(),
    );

    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(901)),
        generation: SessionGeneration::from_number(1),
    };
    let turn = TurnId(
        "01900000-0000-7000-8000-000000000902"
            .parse()
            .expect("uuidv7 turn"),
    );
    let _lease = bindings
        .install(session.to_owned(), run, turn, 1)
        .expect("install lease");

    // Create a real in-process agent-client-protocol connection to obtain a real Responder.
    let (client_io, agent_io) = tokio::io::duplex(16 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, agent_write) = tokio::io::split(agent_io);
    let (entered_tx, entered_rx) = oneshot::channel::<()>();
    let (proceed_tx, proceed_rx) = oneshot::channel::<()>();
    let entered_slot = Arc::new(Mutex::new(Some(entered_tx)));
    let proceed_slot = Arc::new(Mutex::new(Some(proceed_rx)));

    let handler_bindings = bindings.clone();
    let handler_scope = scope.clone();
    let handler_claims = Arc::clone(&claims);
    let client_task = tokio::spawn(async move {
        let transport = agent_client_protocol::ByteStreams::new(
            tokio_util::compat::TokioAsyncWriteCompatExt::compat_write(client_write),
            tokio_util::compat::TokioAsyncReadCompatExt::compat(client_read),
        );
        let _ = Client
            .builder()
            .on_receive_request(
                move |request: RequestPermissionRequest,
                      responder: Responder<RequestPermissionResponse>,
                      cx: ConnectionTo<Agent>| {
                    let bindings = handler_bindings.clone();
                    let custody_scope = handler_scope.clone();
                    let claims = Arc::clone(&handler_claims);
                    let entered_slot = Arc::clone(&entered_slot);
                    let proceed_slot = Arc::clone(&proceed_slot);
                    async move {
                        let context = bindings
                            .active
                            .lock()
                            .expect("lock")
                            .get(session)
                            .cloned()
                            .expect("active context");
                        // Acquire response_guard BEFORE begin_cancel executes!
                        let response_guard = context
                            .track_response(
                                "session/request_permission",
                                responder.id(),
                                responder.cancellation(),
                            )
                            .expect("guard acquired before cancel");
                        let (offer, table) =
                            translate_permission_request(&request).expect("valid offer");
                        let sdk_id = responder.id().clone();
                        let cancel_token = responder.cancellation();
                        // Pause right between track_response() and admit_translated_ask()!
                        let entered = entered_slot.lock().expect("lock").take();
                        if let Some(tx) = entered {
                            let _ = tx.send(());
                        }
                        let proceed = proceed_slot.lock().expect("lock").take();
                        if let Some(rx) = proceed {
                            let _ = rx.await;
                        }
                        match custody_scope.admit_translated_ask(
                            AdmittedAskScope {
                                provider_session_id: session.to_owned(),
                                incarnation: context.incarnation,
                                generation: context.generation,
                                turn: context.turn.expect("turn"),
                                tool_call: None,
                                sdk_id,
                                callback_claims: claims,
                                is_batch: false,
                            },
                            offer,
                            PendingAgentResponder::Permission { responder, table },
                            response_guard,
                            cancel_token,
                            &cx,
                        ) {
                            Err(boxed) => match *boxed {
                                AdmitTranslatedAskError::TurnCancelled {
                                    responder: PendingAgentResponder::Permission { responder, .. },
                                    response_guard,
                                } => {
                                    let _ = responder.respond(RequestPermissionResponse::new(
                                        RequestPermissionOutcome::Cancelled,
                                    ));
                                    drop(response_guard);
                                }
                                _ => panic!("expected TurnCancelled refusal"),
                            },
                            Ok(_) => panic!("late ask after begin_cancel must NOT enter custody"),
                        }
                        Ok(())
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_dispatch(
                |dispatch: Dispatch, _cx: ConnectionTo<Agent>| async move {
                    Ok(Handled::No {
                        message: dispatch,
                        retry: false,
                    })
                },
                agent_client_protocol::on_receive_dispatch!(),
            )
            .connect_to(transport)
            .await;
    });

    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    let mut agent_writer = agent_write;
    let mut agent_lines = BufReader::new(agent_read).lines();

    let ask_frame = json!({
        "jsonrpc": "2.0",
        "id": 901,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": {"toolCallId": "tool-race", "title": "Race ask", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    });
    agent_writer
        .write_all(format!("{ask_frame}\n").as_bytes())
        .await
        .expect("write ask");
    agent_writer.flush().await.expect("flush ask");

    // Wait until the callback has acquired `response_guard` and paused before `admit_translated_ask`.
    entered_rx
        .await
        .expect("callback reached pre-admission barrier");

    // Now invoke `begin_cancel` while the callback holds `response_guard`!
    let cancel_auth = DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: session_event_model::InputId::try_from("input-race-cancel".to_owned())
            .expect("input id"),
        authorization_seq: 1,
        target: AuthorizationTarget::ExistingTurn { turn },
    };
    let drain = bindings
        .begin_cancel(session, &cancel_auth)
        .expect("begin_cancel must return drain");
    let drain_task = tokio::spawn(async move {
        drain.settle_pending_approvals().await;
    });

    // Release the callback to attempt `admit_translated_ask` AFTER `begin_cancel`.
    proceed_tx.send(()).expect("release callback");

    // Drain MUST complete immediately (never hang!) and the peer receives Cancelled.
    drain_task.await.expect("drain completed without hanging");
    let reply_line = agent_lines
        .next_line()
        .await
        .expect("read line")
        .expect("reply frame");
    let reply_json: serde_json::Value = serde_json::from_str(&reply_line).expect("json");
    assert_eq!(
        reply_json,
        json!({"jsonrpc":"2.0","id":901,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    assert!(
        custody.admitted.lock().expect("lock").is_empty(),
        "late ask rejected by atomic cancel check must NOT be stranded in custody"
    );

    drop(agent_writer);
    drop(agent_lines);
    let _ = client_task.now_or_never();
}

struct OrderedCustody {
    trace: Mutex<Vec<&'static str>>,
    admitted: Mutex<Vec<WaitingRequestId>>,
    in_admit_tx: Mutex<Option<oneshot::Sender<()>>>,
    release_admit_rx: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl ApprovalCustodyPort for OrderedCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.trace.lock().expect("lock").push("admit_started");
        if let Some(tx) = self.in_admit_tx.lock().expect("lock").take() {
            let _ = tx.send(());
        }
        if let Some(rx) = self.release_admit_rx.lock().expect("lock").take() {
            let _ = rx.recv();
        }
        self.admitted
            .lock()
            .expect("lock")
            .push(ask.waiting_request().clone());
        self.trace.lock().expect("lock").push("admit_recorded");
    }

    fn wait_ended(&self, event: MacWaitEnded) {
        let (wait_id, _cause) = event.into_parts();
        let already_recorded = self.admitted.lock().expect("lock").contains(&wait_id);
        assert!(
            already_recorded,
            "wait_ended MUST NEVER race ahead of admit_ask recording the wait"
        );
        self.trace.lock().expect("lock").push("wait_ended");
    }

    fn reply_handle_unavailable(&self, _observation: ReplyHandleUnavailable) {}
}

#[tokio::test]
async fn admission_order_serializes_register_and_admit_against_concurrent_emit_turn_stopped() {
    let session = "session-ordered-race";
    let (in_admit_tx, in_admit_rx) = oneshot::channel();
    let (release_admit_tx, release_admit_rx) = std::sync::mpsc::channel();
    let custody = Arc::new(OrderedCustody {
        trace: Mutex::new(Vec::new()),
        admitted: Mutex::new(Vec::new()),
        in_admit_tx: Mutex::new(Some(in_admit_tx)),
        release_admit_rx: Mutex::new(Some(release_admit_rx)),
    });
    let (bindings, scope, claims) = setup_race_bindings(
        session,
        "01900000-0000-7000-8000-00000000c002",
        custody.clone(),
    );

    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(911)),
        generation: SessionGeneration::from_number(1),
    };
    let turn = TurnId(
        "01900000-0000-7000-8000-000000000912"
            .parse()
            .expect("uuidv7 turn"),
    );
    let _lease = bindings
        .install(session.to_owned(), run, turn, 1)
        .expect("install lease");

    let (client_io, agent_io) = tokio::io::duplex(16 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, agent_write) = tokio::io::split(agent_io);
    let (admit_done_tx, admit_done_rx) = oneshot::channel::<()>();
    let admit_done_slot = Arc::new(Mutex::new(Some(admit_done_tx)));

    let handler_bindings = bindings.clone();
    let handler_scope = scope.clone();
    let handler_claims = Arc::clone(&claims);
    let client_task = tokio::spawn(async move {
        let transport = agent_client_protocol::ByteStreams::new(
            tokio_util::compat::TokioAsyncWriteCompatExt::compat_write(client_write),
            tokio_util::compat::TokioAsyncReadCompatExt::compat(client_read),
        );
        let _ = Client
            .builder()
            .on_receive_request(
                move |request: RequestPermissionRequest,
                      responder: Responder<RequestPermissionResponse>,
                      cx: ConnectionTo<Agent>| {
                    let bindings = handler_bindings.clone();
                    let custody_scope = handler_scope.clone();
                    let claims = Arc::clone(&handler_claims);
                    let done_slot = Arc::clone(&admit_done_slot);
                    async move {
                        let context = bindings
                            .active
                            .lock()
                            .expect("lock")
                            .get(session)
                            .cloned()
                            .expect("active context");
                        let response_guard = context
                            .track_response(
                                "session/request_permission",
                                responder.id(),
                                responder.cancellation(),
                            )
                            .expect("guard");
                        let (offer, table) =
                            translate_permission_request(&request).expect("valid offer");
                        let sdk_id = responder.id().clone();
                        let cancel_token = responder.cancellation();
                        // Run synchronous `admit_translated_ask` on a blocking thread so the
                        // concurrent cancel thread can contend on `admission_order`.
                        let result = tokio::task::spawn_blocking(move || {
                            custody_scope.admit_translated_ask(
                                AdmittedAskScope {
                                    provider_session_id: session.to_owned(),
                                    incarnation: context.incarnation,
                                    generation: context.generation,
                                    turn: context.turn.expect("turn"),
                                    tool_call: None,
                                    sdk_id,
                                    callback_claims: claims,
                                    is_batch: false,
                                },
                                offer,
                                PendingAgentResponder::Permission { responder, table },
                                response_guard,
                                cancel_token,
                                &cx,
                            )
                        })
                        .await
                        .expect("join blocking");
                        assert!(result.is_ok(), "first ask must admit cleanly");
                        if let Some(tx) = done_slot.lock().expect("lock").take() {
                            let _ = tx.send(());
                        }
                        Ok(())
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_dispatch(
                |dispatch: Dispatch, _cx: ConnectionTo<Agent>| async move {
                    Ok(Handled::No {
                        message: dispatch,
                        retry: false,
                    })
                },
                agent_client_protocol::on_receive_dispatch!(),
            )
            .connect_to(transport)
            .await;
    });

    use tokio::io::AsyncWriteExt as _;
    let mut agent_writer = agent_write;
    let ask_frame = json!({
        "jsonrpc": "2.0",
        "id": 912,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": {"toolCallId": "tool-ord", "title": "Ordered ask", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    });
    agent_writer
        .write_all(format!("{ask_frame}\n").as_bytes())
        .await
        .expect("write ask");
    agent_writer.flush().await.expect("flush ask");

    // Wait until `admit_translated_ask` has registered in harness AND entered `custody.admit_ask`.
    in_admit_rx
        .await
        .expect("admit_ask entered under admission_order");

    // Capture the live turn's cancellation token so we can deterministically observe that
    // `begin_cancel` has executed `drain.mark_cancelling()` and is now waiting on
    // `admission_order` inside `emit_turn_stopped` (zero `yield_now()` or sleeps!).
    let cancelling = bindings
        .active
        .lock()
        .expect("lock")
        .get(session)
        .expect("active context")
        .cancelling
        .clone();

    // Start `begin_cancel` concurrently on another thread while `admit_ask` holds `admission_order`.
    let cancel_bindings = bindings.clone();
    let cancel_auth = DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: session_event_model::InputId::try_from("input-ord-cancel".to_owned())
            .expect("input id"),
        authorization_seq: 1,
        target: AuthorizationTarget::ExistingTurn { turn },
    };
    let cancel_thread =
        std::thread::spawn(move || cancel_bindings.begin_cancel(session, &cancel_auth));
    cancelling.cancelled().await;
    // While `admit_ask` still holds `admission_order`, `wait_ended` cannot have fired yet!
    assert_eq!(
        *custody.trace.lock().expect("lock"),
        vec!["admit_started"],
        "emit_turn_stopped must remain blocked behind admission_order until admit_ask finishes"
    );

    // Release `admit_ask`; `emit_turn_stopped` MUST run strictly AFTER `admit_recorded`.
    release_admit_tx.send(()).expect("release admit");
    admit_done_rx.await.expect("admit completed");
    let _drain = cancel_thread
        .join()
        .expect("cancel thread joined")
        .expect("begin_cancel returned drain");

    assert_eq!(
        *custody.trace.lock().expect("lock"),
        vec!["admit_started", "admit_recorded", "wait_ended"],
        "emit_turn_stopped must wait for admit_ask to finish under admission_order"
    );

    drop(agent_writer);
    drop(agent_read);
    let _ = client_task.now_or_never();
}
