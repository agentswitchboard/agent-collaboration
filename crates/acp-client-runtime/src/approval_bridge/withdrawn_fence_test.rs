//! Deterministic proofs for pre-admission peer withdrawal (`$/cancel_request` before
//! `admit_translated_ask`) on both single and batch JSON-RPC requests (REV-02).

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
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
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
}

impl ApprovalCustodyPort for RecordingCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        if let Ok(mut list) = self.admitted.lock() {
            list.push(ask.waiting_request().clone());
        }
    }

    fn wait_ended(&self, _ended: MacWaitEnded) {}

    fn reply_handle_unavailable(&self, _unavailable: ReplyHandleUnavailable) {}
}

struct CaseSetup {
    bindings: OwnerApprovalBindings<TestPayloads>,
    scope: ConnectionApprovalScope,
    harness: Arc<AcpApprovalHarness>,
    claims: Arc<ProviderCallbackClaims>,
}

fn setup_case(
    session: &str,
    binding_uuid: &str,
    custody: Arc<RecordingCustody>,
) -> Result<CaseSetup, String> {
    let (harness_values, _, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z"
            .parse()
            .map_err(|err| format!("timestamp: {err}"))?,
    ));
    let attachment = AcpApprovalCustodyAttachment::new(
        custody,
        Arc::clone(&harness),
        harness_values,
        clock.clone(),
    );
    let request_id = workspace_ids::RequestId::try_from(binding_uuid.to_owned())
        .map_err(|err| format!("binding req id: {err}"))?;
    let local_binding = owner_values.allocate_session_binding(request_id);
    attachment.register_local_session_binding(session.to_owned(), local_binding);
    let policy: Arc<crate::AcpRequestPolicy<TestPayloads>> = Arc::new(StubPort);
    let bindings = OwnerApprovalBindings::<TestPayloads>::new(
        Arc::new(Mutex::new(HashMap::new())),
        policy,
        CancellationToken::new(),
    );
    bindings.attach_approval_custody(
        attachment,
        crate::approval_bridge::NoAnswerCarriers::of(&crate::test_behavior::TestProviderBehavior),
    );
    let scope = bindings
        .approval_custody()
        .ok_or_else(|| "missing attached custody scope".to_owned())?;
    let claims = Arc::new(ProviderCallbackClaims::new(clock));
    Ok(CaseSetup {
        bindings,
        scope,
        harness,
        claims,
    })
}

async fn assert_already_withdrawn(
    is_batch: bool,
    retire_scope_before_admit: bool,
) -> Result<(), String> {
    let session = match (is_batch, retire_scope_before_admit) {
        (true, _) => "session-already-withdrawn-batch",
        (false, true) => "session-withdrawn-and-retired",
        (false, false) => "session-already-withdrawn-single",
    };
    let custody = Arc::new(RecordingCustody::default());
    let setup = setup_case(
        session,
        match (is_batch, retire_scope_before_admit) {
            (true, _) => "01900000-0000-7000-8000-00000000c022",
            (false, true) => "01900000-0000-7000-8000-00000000c023",
            (false, false) => "01900000-0000-7000-8000-00000000c021",
        },
        Arc::clone(&custody),
    )?;
    let run = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(if is_batch { 942 } else { 941 })),
        generation: SessionGeneration::from_number(1),
    };
    let turn = TurnId(uuid::Uuid::from_u128(if is_batch {
        0x0190_0000_0000_7000_8000_0000_0000_0942
    } else {
        0x0190_0000_0000_7000_8000_0000_0000_0941
    }));
    let lease = setup
        .bindings
        .install(session.to_owned(), run, turn, 1)
        .map_err(|err| format!("install lease failed: {err:?}"))?;
    let barrier = Arc::clone(
        &setup
            .bindings
            .active
            .lock()
            .map_err(|_| "bindings lock poisoned".to_owned())?
            .get(session)
            .ok_or_else(|| "missing active context".to_owned())?
            .responses,
    );

    let ask_frame = json!({
        "jsonrpc": "2.0",
        "id": 941,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": {"toolCallId": "tool-withdrawn", "title": "Withdrawn ask", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    });
    let incoming_frame = if is_batch {
        let sibling_frame = json!({
            "jsonrpc": "2.0",
            "id": 942,
            "method": "session/request_permission",
            "params": {
                "sessionId": session,
                "toolCall": {"toolCallId": "tool-sibling", "title": "Live sibling", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        });
        json!([ask_frame, sibling_frame]).to_string()
    } else {
        ask_frame.to_string()
    };
    if setup.claims.incoming(incoming_frame).is_none() {
        return Err("initial claim did not register".to_owned());
    }

    let (guard_acquired_tx, guard_acquired_rx) = oneshot::channel::<()>();
    let (result_tx, result_rx) = oneshot::channel::<Result<(), String>>();
    let guard_tx_slot = Arc::new(Mutex::new(Some(guard_acquired_tx)));
    let result_tx_slot = Arc::new(Mutex::new(Some(result_tx)));

    let (client_io, agent_io) = tokio::io::duplex(16 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (agent_read, mut agent_writer) = tokio::io::split(agent_io);
    let mut agent_lines = BufReader::new(agent_read).lines();

    let handler_bindings = setup.bindings.clone();
    let handler_scope = setup.scope.clone();
    let handler_claims = Arc::clone(&setup.claims);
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
                    let result_tx = Arc::clone(&result_tx_slot);
                    async move {
                        let context = match bindings
                            .active
                            .lock()
                            .map_err(|_| "bindings lock poisoned".to_owned())
                            .and_then(|map| {
                                map.get(session)
                                    .cloned()
                                    .ok_or_else(|| "missing active context".to_owned())
                            }) {
                            Ok(context) => context,
                            Err(err) => {
                                if let Ok(mut slot) = result_tx.lock()
                                    && let Some(tx) = slot.take()
                                {
                                    let _ = tx.send(Err(err));
                                }
                                return Ok(());
                            }
                        };
                        let Some(response_guard) = context.track_response(
                            "session/request_permission",
                            responder.id(),
                            responder.cancellation(),
                        ) else {
                            if let Ok(mut slot) = result_tx.lock()
                                && let Some(tx) = slot.take()
                            {
                                let _ = tx.send(Err("missing response guard".to_owned()));
                            }
                            return Ok(());
                        };
                        let cancel_token = responder.cancellation();
                        if let Ok(mut slot) = guard_tx.lock()
                            && let Some(tx) = slot.take()
                        {
                            let _ = tx.send(());
                        }
                        // Spawn off the ACP SDK reader loop so `$/cancel_request` is read immediately.
                        let spawn_cx = cx.clone();
                        let _ = cx.spawn(async move {
                            let outcome = async {
                                cancel_token.cancelled().await;
                                if !cancel_token.is_cancelled() {
                                    return Err("cancellation token not cancelled".to_owned());
                                }
                                if retire_scope_before_admit && response_guard.scope_is_active() {
                                    return Err(
                                        "expected owner scope already retired before admit"
                                            .to_owned(),
                                    );
                                }
                                let (offer, table) = translate_permission_request(&request)
                                    .map_err(|err| format!("translate offer: {err}"))?;
                                let sdk_id = responder.id().clone();
                                let turn = context.turn.ok_or_else(|| "missing turn".to_owned())?;
                                match custody_scope.admit_translated_ask(
                                    AdmittedAskScope {
                                        provider_session_id: session.to_owned(),
                                        incarnation: context.incarnation,
                                        generation: context.generation,
                                        turn,
                                        tool_call: None,
                                        sdk_id,
                                        callback_claims: claims,
                                        is_batch,
                                    },
                                    offer,
                                    PendingAgentResponder::Permission { responder, table },
                                    response_guard,
                                    cancel_token,
                                    &spawn_cx,
                                ) {
                                    Err(err)
                                        if matches!(
                                            *err,
                                            AdmitTranslatedAskError::AlreadyWithdrawn
                                        ) =>
                                    {
                                        Ok(())
                                    }
                                    Ok(_) => {
                                        Err("already-cancelled ask admitted to custody".to_owned())
                                    }
                                    Err(_) => {
                                        Err("unexpected admit_translated_ask error".to_owned())
                                    }
                                }
                            }
                            .await;
                            if let Ok(mut slot) = result_tx.lock()
                                && let Some(tx) = slot.take()
                            {
                                let _ = tx.send(outcome);
                            }
                            Ok(())
                        });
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

    agent_writer
        .write_all(format!("{ask_frame}\n").as_bytes())
        .await
        .map_err(|err| format!("write ask: {err}"))?;
    agent_writer
        .flush()
        .await
        .map_err(|err| format!("flush ask: {err}"))?;
    guard_acquired_rx
        .await
        .map_err(|err| format!("wait guard: {err}"))?;

    if retire_scope_before_admit {
        // Retire the owner scope BEFORE sending `$/cancel_request` so BOTH
        // `!response_guard.scope_is_active()` AND `request_cancellation.is_cancelled()` are
        // simultaneously true when `admit_translated_ask` runs.
        setup.bindings.apply_membership(
            session,
            run.incarnation,
            TurnMembership::Retire(run.generation),
        );
    }

    let cancel_frame = json!({
        "jsonrpc": "2.0",
        "method": "$/cancel_request",
        "params": {"requestId": 941}
    });
    agent_writer
        .write_all(format!("{cancel_frame}\n").as_bytes())
        .await
        .map_err(|err| format!("write cancel: {err}"))?;
    agent_writer
        .flush()
        .await
        .map_err(|err| format!("flush cancel: {err}"))?;

    result_rx
        .await
        .map_err(|err| format!("wait handler: {err}"))??;

    // Closing the barrier drains immediately because `AlreadyWithdrawn` dropped `response_guard`.
    setup.bindings.apply_membership(
        session,
        run.incarnation,
        TurnMembership::Retire(run.generation),
    );
    barrier.wait_drained().await;

    let admitted_count = custody
        .admitted
        .lock()
        .map_err(|_| "custody lock poisoned".to_owned())?
        .len();
    if admitted_count != 0 {
        return Err(format!("expected 0 admitted asks, got {admitted_count}"));
    }
    if setup.harness.slot_count() != 0 {
        return Err(format!(
            "expected 0 harness slots, got {}",
            setup.harness.slot_count()
        ));
    }

    if is_batch {
        let batch_out = json!([
            {"jsonrpc": "2.0", "id": 941, "error": {"code": -32603, "message": "dropped"}},
            {"jsonrpc": "2.0", "id": 942, "result": {"outcome": {"outcome": "cancelled"}}}
        ])
        .to_string();
        let (filtered, _ids) = setup.claims.outgoing(batch_out);
        let filtered_raw = filtered.ok_or_else(|| "sibling batch reply was dropped".to_owned())?;
        let filtered_json: serde_json::Value =
            serde_json::from_str(&filtered_raw).map_err(|err| format!("parse filtered: {err}"))?;
        let expected = json!([{
            "jsonrpc": "2.0",
            "id": 942,
            "result": {"outcome": {"outcome": "cancelled"}}
        }]);
        if filtered_json != expected {
            return Err(format!(
                "expected filtered batch {expected}, got {filtered_json}"
            ));
        }
    } else if setup.claims.incoming(ask_frame.to_string()).is_none() {
        return Err("silently retired single claim still blocked (peer_id, method)".to_owned());
    }

    tokio::task::yield_now().await;
    if agent_lines.next_line().now_or_never().is_some() {
        return Err("withdrawn request produced an ACP reply on the wire".to_owned());
    }

    drop(lease);
    drop(agent_writer);
    drop(agent_lines);
    let _ = client_task.now_or_never();
    Ok(())
}

#[tokio::test]
async fn already_cancelled_single_request_is_not_admitted_and_retires_claim_silently() {
    assert_already_withdrawn(false, false)
        .await
        .expect("single pre-cancelled ask fence");
}

#[tokio::test]
async fn already_cancelled_batch_request_is_not_admitted_and_suppresses_batch_member() {
    assert_already_withdrawn(true, false)
        .await
        .expect("batch pre-cancelled ask fence");
}

#[tokio::test]
async fn peer_withdrawal_beats_owner_scope_cancellation_before_admission() {
    assert_already_withdrawn(false, true)
        .await
        .expect("peer withdrawal must beat owner-scope cancellation");
}
