//! Deterministic proofs for live-scope admission fencing under `admission_order` (REV-02)
//! and zero retained cancellation tombstones across repeated cancelled turns (REV-05).

use crate::approval_turn_cancellation::{AcpApprovalConnection, AcpResponseTracking};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{
    Agent, Client, ConnectionTo, Dispatch, Handled, Responder,
    schema::v1::{RequestPermissionRequest, RequestPermissionResponse},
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
    StopRequestsCause, TurnMembership,
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    sync::oneshot,
};
use tokio_util::sync::CancellationToken;

use crate::{
    acp_transport::TransportRun,
    approval_bridge::{
        AcpApprovalCustodyAttachment, AcpApprovalHarness, AdmitTranslatedAskError,
        AdmittedAskScope, ConnectionApprovalScope, PendingAgentResponder,
        translate_permission_request,
    },
    approval_turn_cancellation::OwnerApprovalBindings,
    provider_callback_claims::ProviderCallbackClaims,
};

struct TestPayloads;
impl RequestPolicyPayloads for TestPayloads {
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

struct StubPort;
impl RequestPolicy<TestPayloads> for StubPort {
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

#[derive(Default)]
struct RecordingCustody {
    admitted: Mutex<Vec<WaitingRequestId>>,
    unavailable: Mutex<Vec<WaitingRequestId>>,
}

impl ApprovalCustodyPort for RecordingCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.admitted
            .lock()
            .expect("lock")
            .push(ask.waiting_request().clone());
    }

    fn wait_ended(&self, _event: MacWaitEnded) {}

    fn reply_handle_unavailable(&self, observation: ReplyHandleUnavailable) {
        self.unavailable
            .lock()
            .expect("lock")
            .push(observation.into_waiting_request());
    }
}

fn setup_scope_bindings(
    session: &str,
    binding_uuid: &str,
    custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
) -> (
    OwnerApprovalBindings<TestPayloads>,
    ConnectionApprovalScope,
    Arc<AcpApprovalHarness>,
    Arc<ProviderCallbackClaims>,
) {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let (harness_values, _, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let attachment = AcpApprovalCustodyAttachment::new(
        custody,
        Arc::clone(&harness),
        harness_values,
        clock.clone(),
    );
    let local_binding = owner_values.allocate_session_binding(
        workspace_ids::RequestId::try_from(binding_uuid.to_owned()).expect("req id"),
    );
    attachment.register_local_session_binding(session.to_owned(), local_binding);
    let policy: Arc<crate::AcpRequestPolicy<TestPayloads>> = Arc::new(StubPort);
    let bindings = OwnerApprovalBindings::new(
        Arc::new(Mutex::new(HashMap::new())),
        policy,
        CancellationToken::new(),
    );
    bindings.attach_approval_custody(
        attachment,
        crate::approval_bridge::NoAnswerCarriers::of(&crate::test_behavior::TestProviderBehavior),
    );
    let scope = bindings.approval_custody().expect("attached");
    let claims = Arc::new(ProviderCallbackClaims::new(clock));
    (bindings, scope, harness, claims)
}

#[tokio::test]
async fn generation_retirement_before_register_wait_fences_admission_and_drains_barrier() {
    let session = "session-retire-fence";
    let custody = Arc::new(RecordingCustody::default());
    let (bindings, scope, harness, claims) = setup_scope_bindings(
        session,
        "01900000-0000-7000-8000-00000000c010",
        custody.clone(),
    );

    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(920)),
        generation: SessionGeneration::from_number(1),
    };
    let turn = TurnId(
        "01900000-0000-7000-8000-000000000921"
            .parse()
            .expect("uuidv7 turn"),
    );
    let _lease = bindings
        .install(session.to_owned(), run, turn, 1)
        .expect("install lease");
    let barrier = Arc::clone(
        &bindings
            .active
            .lock()
            .expect("lock")
            .get(session)
            .expect("active context")
            .responses,
    );

    let (guard_acquired_tx, guard_acquired_rx) = oneshot::channel::<()>();
    let (resume_admit_tx, resume_admit_rx) = oneshot::channel::<()>();
    let guard_tx_slot = Arc::new(Mutex::new(Some(guard_acquired_tx)));
    let resume_rx_slot = Arc::new(Mutex::new(Some(resume_admit_rx)));

    let (client_io, agent_io) = tokio::io::duplex(16 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, mut agent_writer) = tokio::io::split(agent_io);
    let mut agent_lines = BufReader::new(agent_read).lines();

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
                    let guard_tx = Arc::clone(&guard_tx_slot);
                    let resume_rx = Arc::clone(&resume_rx_slot);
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
                            .expect("response guard tracked while scope still open");

                        // Pause right between `track_response` and `admit_translated_ask` while
                        // generation retirement closes the scope and snapshots harness waits.
                        if let Some(tx) = guard_tx.lock().expect("lock").take() {
                            let _ = tx.send(());
                        }
                        let rx = resume_rx.lock().expect("lock").take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }

                        let (offer, table) =
                            translate_permission_request(&request).expect("valid offer");
                        let sdk_id = responder.id().clone();
                        let cancel_token = responder.cancellation();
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
                            Ok(_) => panic!("retired generation ask must NEVER admit to custody"),
                            Err(err) => match *err {
                                AdmitTranslatedAskError::TurnCancelled {
                                    responder: PendingAgentResponder::Permission { responder, .. },
                                    response_guard,
                                } => {
                                    let _ = responder.respond(RequestPermissionResponse::new(
                                        agent_client_protocol::schema::v1::RequestPermissionOutcome::Cancelled,
                                    ));
                                    drop(response_guard);
                                }
                                _ => panic!("expected TurnCancelled refusal for retired scope"),
                            },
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

    let ask_frame = json!({
        "jsonrpc": "2.0",
        "id": 921,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": {"toolCallId": "tool-retire", "title": "Retired ask", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    });
    agent_writer
        .write_all(format!("{ask_frame}\n").as_bytes())
        .await
        .expect("write ask");
    agent_writer.flush().await.expect("flush ask");

    guard_acquired_rx
        .await
        .expect("callback paused holding PermissionResponseGuard");

    // Generation retirement runs BEFORE the callback reaches `admit_translated_ask`!
    bindings.apply_membership(
        session,
        run.incarnation,
        TurnMembership::Retire(run.generation),
    );
    assert!(
        !barrier.is_open(),
        "generation retirement must close response barrier"
    );

    // Resume callback; live-scope check inside `admission_order` must refuse admission cleanly
    // and drop `response_guard` so the barrier drains immediately.
    resume_admit_tx.send(()).expect("resume callback");

    let reply_line = agent_lines
        .next_line()
        .await
        .expect("read line")
        .expect("cancel reply");
    let reply_json: serde_json::Value = serde_json::from_str(&reply_line).expect("json");
    assert_eq!(
        reply_json,
        json!({"jsonrpc":"2.0","id":921,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    barrier.wait_drained().await;
    assert!(
        custody.admitted.lock().expect("lock").is_empty(),
        "retired generation ask must NEVER be admitted to custody or raised"
    );
    assert_eq!(harness.slot_count(), 0);

    drop(agent_writer);
    drop(agent_lines);
    let _ = client_task.now_or_never();
}

#[test]
fn repeated_cancelled_turns_on_open_connection_retain_zero_harness_state() {
    let session = "session-zero-tombstones";
    let custody = Arc::new(RecordingCustody::default());
    let (bindings, _scope, harness, _claims) =
        setup_scope_bindings(session, "01900000-0000-7000-8000-00000000c011", custody);
    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(930)),
        generation: SessionGeneration::from_number(1),
    };

    for idx in 1u64..=100u64 {
        let turn = TurnId(uuid::Uuid::from_u128(
            0x0190_0000_0000_7000_8000_0000_0000_0000 + u128::from(idx),
        ));
        let lease = bindings
            .install(session.to_owned(), run, turn, idx)
            .expect("install lease");
        let cancel_auth = DispatchAuthorization {
            incarnation: run.incarnation,
            run: run.generation,
            input_id: session_event_model::InputId::try_from(format!("input-cancel-{idx}"))
                .expect("input id"),
            authorization_seq: idx,
            target: AuthorizationTarget::ExistingTurn { turn },
        };
        let drain = bindings
            .begin_cancel(session, &cancel_auth)
            .expect("begin_cancel succeeds");
        drop(drain);
        drop(lease);
    }

    assert_eq!(
        harness.slot_count(),
        0,
        "100 cancelled turns on one open connection must leave 0 retained harness slots"
    );
    assert!(
        bindings.active.lock().expect("lock").is_empty(),
        "all finished cancelled turn scopes must be dropped"
    );
}
