//! V11 rows 5 & 8: form turn-binding, session close, connection loss, queue refusal, and no turn-stop on Central cancel/timeout.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use acp_client_runtime::{AgentSessionClient, ApprovalPortOutcome, OwnerApprovalLease};
use approval_request_protocol::{HolderEnding, ProviderCancellation};
use provider_session_machines::{
    SessionGeneration,
    session_owner::{AuthorizationTarget, DispatchAuthorization, OwnerIncarnation},
    session_turn_machine::TurnId,
};
use router_clock::ManualClock;
use serde_json::{Value, json};
use session_event_model::{
    ApprovalRequest, QuestionRequest, QuestionResponse,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use switchboard_approval_ports::{
    ApprovalHarnessPort, LocalApprovalRefusal, MacWaitCause, ProviderAskEnding, ReplyHandoverKind,
    ReplyKind, ReplySubmissionKind,
};
use switchboard_harness_contracts::{
    ApprovalContext, Decision, ExactScope, ExactTurn, RequestCancellation,
    RequestCancellationSignal, RequestFuture, RequestPolicy, StopRequestsCause, TransportRun,
    TurnMembership,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::approval_bridge_support::{
    ConnectedWireFixture, LiveSignal, SESSION, WirePayloads, deterministic_turn_id,
    open_scripted_wire, setup_connected_client,
};

#[derive(Default)]
struct ManagedFormPolicy {
    consulted: AtomicUsize,
    cancel: Option<FormCancelProbe>,
}

struct FormCancelProbe {
    entered: CancellationToken,
    release: CancellationToken,
    applied: mpsc::UnboundedSender<ApprovalContext<u64>>,
}

impl RequestPolicy<WirePayloads> for ManagedFormPolicy {
    fn decide_approval(
        &self,
        _: ApprovalContext<u64>,
        _: ApprovalRequest,
        _: RequestCancellation,
    ) -> RequestFuture<'_, Decision<ApprovalPortOutcome>> {
        self.consulted.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Decision::Answer(ApprovalPortOutcome::Cancelled) })
    }

    fn decide_question(
        &self,
        _: ApprovalContext<u64>,
        _: QuestionRequest,
        _: RequestCancellation,
    ) -> RequestFuture<'_, Decision<QuestionResponse>> {
        self.consulted.fetch_add(1, Ordering::SeqCst);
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
        self.consulted.fetch_add(1, Ordering::SeqCst);
        Some(ManagedInteractionRefusal::SessionWithoutApprovals)
    }

    #[expect(
        clippy::expect_used,
        reason = "Dropping the cancellation observer invalidates the fixture."
    )]
    fn cancel_after_managed_refusal(&self, context: ApprovalContext<u64>) -> RequestFuture<'_, ()> {
        self.consulted.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if let Some(cancel) = &self.cancel {
                cancel.entered.cancel();
                cancel.release.cancelled().await;
                cancel
                    .applied
                    .send(context)
                    .expect("fixture is observing the cancellation");
            }
        })
    }

    fn stop_all(&self, _: u64, _: ExactTurn, _: StopRequestsCause) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn form_approval_request(id: u64) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":"elicitation/create", "params":{
        "mode":"form", "sessionId":SESSION, "message":"Enter a note",
        "requestedSchema":{"type":"object", "properties":{"note":{"type":"string"}}}
    }})
}

fn open_form_session(client: &AgentSessionClient<WirePayloads>) -> TransportRun {
    let run = TransportRun {
        incarnation: OwnerIncarnation(deterministic_turn_id(1).0),
        generation: SessionGeneration::from_number(1),
    };
    client.owner_wire().open_route(run, SESSION.to_owned());
    assert!(client.owner_wire().activate_route(run));
    run
}

#[expect(
    clippy::expect_used,
    reason = "A missing turn lease invalidates the form fixture."
)]
fn install_form_turn(
    client: &AgentSessionClient<WirePayloads>,
    run: TransportRun,
    turn: TurnId,
    operation: u64,
) -> OwnerApprovalLease<WirePayloads> {
    client.owner_wire().apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );
    client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn, operation)
        .expect("approval lease for the form's turn")
}

#[tokio::test]
async fn elicitation_form_without_running_turn_approval_refuses_without_invoking_policy() {
    let policy = Arc::new(ManagedFormPolicy::default());
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (client, mut peer) = open_scripted_wire::<WirePayloads>(policy.clone(), clock).await;
    let run = open_form_session(&client);
    let turn = deterministic_turn_id(1);
    client.owner_wire().apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );

    peer.send(form_approval_request(601)).await;

    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":601,"result":{"action":"cancel"}})
    );
    peer.sync().await;
    assert_eq!(policy.consulted.load(Ordering::SeqCst), 0);
    client.shutdown().await;
}

#[tokio::test]
async fn managed_form_refusal_cancel_targets_only_admitted_turn_after_turn_replacement() {
    let (applied, mut cancellations) = mpsc::unbounded_channel();
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    let policy = Arc::new(ManagedFormPolicy {
        cancel: Some(FormCancelProbe {
            entered: entered.clone(),
            release: release.clone(),
            applied,
        }),
        ..ManagedFormPolicy::default()
    });
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (client, mut peer) = open_scripted_wire::<WirePayloads>(policy.clone(), clock).await;
    let run = open_form_session(&client);
    let turn_1 = deterministic_turn_id(1);
    let turn_2 = deterministic_turn_id(2);
    let lease_1 = install_form_turn(&client, run, turn_1, 1);

    peer.send(form_approval_request(602)).await;
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":602,"result":{"action":"cancel"}})
    );
    entered.cancelled().await;
    client.owner_wire().apply_membership(
        run.incarnation,
        TurnMembership::End {
            run: run.generation,
            turn: turn_1,
        },
    );
    drop(lease_1);
    let _lease_2 = install_form_turn(&client, run, turn_2, 2);
    release.cancel();

    let cancelled = cancellations
        .recv()
        .await
        .expect("managed cancellation reaches the policy");
    assert_eq!(
        cancelled.scope,
        ExactScope::Turn(ExactTurn { run, turn: turn_1 })
    );
    assert_eq!(cancelled.context, 1);
    assert_eq!(client.owner_wire().current_turn(run), Some(turn_2));
    peer.sync().await;
    assert_eq!(policy.consulted.load(Ordering::SeqCst), 2);
    assert!(matches!(
        cancellations.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    client.shutdown().await;
}

#[tokio::test]
async fn central_cancel_and_timeout_do_not_stop_turn_while_non_custody_refusal_keeps_policy() {
    let ConnectedWireFixture {
        client,
        mut peer,
        custody,
        harness,
        custody_values,
        managed_cancel_calls,
        run,
        turn,
        ..
    } = setup_connected_client().await;
    let _lease = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn, 1)
        .expect("lease");
    peer.send(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tool-ct",
                "title": "Check timeout",
                "kind": "execute",
                "status": "pending"
            }
        }
    }))
    .await;
    peer.sync().await;

    // 1. Permission ended by Central TimedOut -> agent gets cancelled, ZERO managed_cancel_calls!
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 201,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": "tool-ct", "title": "Timed out", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    }))
    .await;
    let waits = custody.wait_admitted(1).await;
    let outcome = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[0].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::TimedOut {},
        }),
    ));
    assert_eq!(
        outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":201,"result":{"outcome":{"outcome":"cancelled"}}})
    );

    // 2. Permission ended by Central Cancelled -> agent gets cancelled, ZERO managed_cancel_calls!
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 202,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": "tool-ct", "title": "Cancelled", "kind": "execute"},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
        }
    }))
    .await;
    let waits = custody.wait_admitted(2).await;
    let outcome = harness.submit_started_reply(custody_values.started_reply_submission(
        waits[1].clone(),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Cancelled {
                reason: ProviderCancellation::RequesterGone {},
            },
        }),
    ));
    assert_eq!(
        outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":202,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    peer.sync().await;
    assert_eq!(
        managed_cancel_calls.load(Ordering::SeqCst),
        0,
        "Central cancel/timeout must NOT stop the turn"
    );

    // 3. An unknown field kind ("photo") cannot be shown, stays out of custody, and never cancels
    //    the turn (number + pattern forms now enter custody and are proven in the dedicated suite).
    peer.send(json!({
        "jsonrpc": "2.0", "id": 203, "method": "elicitation/create",
        "params": {
            "mode": "form", "sessionId": SESSION, "message": "Unknown field",
            "requestedSchema": {"type": "object", "properties": {"pic": {"type": "photo"}}}
        }
    }))
    .await;
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":203,"result":{"action":"cancel"}})
    );
    peer.sync().await;
    assert_eq!(custody.admitted.lock().expect("lock").len(), 2);
    assert_eq!(
        managed_cancel_calls.load(Ordering::SeqCst),
        0,
        "an unshowable form must NOT cancel the turn"
    );

    client.shutdown().await;
}

#[tokio::test]
async fn form_stays_bound_to_admitted_turn_and_session_close_and_connection_loss_report_ended() {
    let ConnectedWireFixture {
        client,
        mut peer,
        custody,
        harness,
        custody_values,
        run,
        turn: turn_1,
        ..
    } = setup_connected_client().await;
    let lease_1 = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn_1, 1)
        .expect("lease 1");

    // Admit session form on turn_1.
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 301,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Turn 1 form",
            "requestedSchema": {
                "type": "object",
                "properties": {"note": {"type": "string"}}
            }
        }
    }))
    .await;
    let waits = custody.wait_admitted(1).await;
    let form_wait = waits[0].clone();

    // 1. Ordinary turn completion (TurnMembership::End + dropping lease_1) MUST NOT fabricate
    // TurnStopRequested! Keep form_wait LIVE across turn_2 install + cancel to prove it stays
    // bound to turn_1 and is never moved onto turn_2.
    client.owner_approval_bindings().apply_membership_for_test(
        SESSION,
        run.incarnation,
        TurnMembership::End {
            run: run.generation,
            turn: turn_1,
        },
    );
    client.owner_wire().apply_membership(
        run.incarnation,
        TurnMembership::End {
            run: run.generation,
            turn: turn_1,
        },
    );
    drop(lease_1);
    peer.sync().await;
    assert!(
        custody.ended.lock().expect("lock").is_empty(),
        "ordinary turn completion must NOT project TurnStopRequested"
    );

    // 2. Install turn_2 while form_wait from turn_1 is STILL LIVE, admit cancelled_wait on turn_2,
    // and cancel turn_2 via explicit begin_cancel: TurnStopRequested MUST fire ONLY for
    // cancelled_wait (NOT for live form_wait from turn_1!).
    let turn_2 = deterministic_turn_id(2);
    client.owner_wire().apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn: turn_2,
        },
    );
    let _lease_2 = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn_2, 2)
        .expect("lease 2");
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 302,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Turn 2 form",
            "requestedSchema": {
                "type": "object",
                "properties": {"note": {"type": "string"}}
            }
        }
    }))
    .await;
    let waits = custody.wait_admitted(2).await;
    let cancelled_wait = waits[1].clone();
    let cancel_auth = DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: session_event_model::InputId::try_from("input-cancel-1".to_owned())
            .expect("valid input id"),
        authorization_seq: 1,
        target: AuthorizationTarget::ExistingTurn { turn: turn_2 },
    };
    let _drain = client
        .owner_approval_bindings()
        .begin_cancel(SESSION, &cancel_auth)
        .expect("explicit turn cancel");
    let stopped = custody
        .wait_ended_event(MacWaitCause::TurnStopRequested)
        .await;
    assert_eq!(stopped, cancelled_wait);
    assert!(
        !custody
            .ended
            .lock()
            .expect("lock")
            .iter()
            .any(|(id, _)| id == &form_wait),
        "cancelling turn_2 must NOT end live form_wait admitted on turn_1"
    );

    // Pre-submit revoke/release on still-live form_wait blocks subsequent submit_started_reply
    // with SlotGoneBeforeSubmission and writes ZERO frame to the peer.
    harness.revoke_wait_binding(custody_values.revoke_wait_binding(form_wait.clone()));
    let _ =
        harness.release_unstarted_wait(custody_values.release_unstarted_wait(form_wait.clone()));
    let blocked = harness.submit_started_reply(custody_values.started_reply_submission(
        form_wait,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
    ));
    assert_eq!(
        blocked.kind(),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );

    // Post-submit: once submit_started_reply hands the reply to the real SDK, a second submit
    // cannot undo or double-write (returns SlotGoneBeforeSubmission; peer observes one reply).
    let submitted = harness.submit_started_reply(custody_values.started_reply_submission(
        cancelled_wait.clone(),
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
    ));
    assert_eq!(
        submitted.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":302,"result":{"action":"cancel"}})
    );
    let second_submit = harness.submit_started_reply(custody_values.started_reply_submission(
        cancelled_wait,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
    ));
    assert_eq!(
        second_submit.kind(),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );

    // 3. Run-generation retirement emits ReplyHandleUnavailable (NEVER SessionClosed!).
    let turn_3 = deterministic_turn_id(3);
    client.owner_wire().apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn: turn_3,
        },
    );
    drop(_lease_2);
    let _lease_3 = client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), run, turn_3, 3)
        .expect("lease 3");
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 303,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Turn 3 form",
            "requestedSchema": {
                "type": "object",
                "properties": {"note": {"type": "string"}}
            }
        }
    }))
    .await;
    let waits = custody.wait_admitted(3).await;
    let retired_wait = waits[2].clone();
    // Admit a second form on turn_3 so we can verify queue-accept followed immediately by peer drop.
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 304,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Drop after queue",
            "requestedSchema": {
                "type": "object",
                "properties": {"note": {"type": "string"}}
            }
        }
    }))
    .await;
    let waits = custody.wait_admitted(4).await;
    let drop_wait = waits[3].clone();

    client.owner_approval_bindings().apply_membership_for_test(
        SESSION,
        run.incarnation,
        TurnMembership::Retire(run.generation),
    );
    client
        .owner_wire()
        .apply_membership(run.incarnation, TurnMembership::Retire(run.generation));
    custody.wait_unavailable_event(&retired_wait).await;
    assert!(
        !custody
            .ended
            .lock()
            .expect("lock")
            .iter()
            .any(|(id, cause)| id == &retired_wait && *cause == MacWaitCause::SessionClosed),
        "generation retirement must NOT project SessionClosed"
    );

    // 4. Explicit session close emits SessionClosed; queue-accept followed by immediate transport
    // drop reports HandedToConnection; post-close submit reports NotHandedOver.
    client
        .owner_approval_bindings()
        .notify_session_closed(SESSION);
    let closed_wait = custody.wait_ended_event(MacWaitCause::SessionClosed).await;
    assert!(closed_wait == retired_wait || closed_wait == drop_wait);

    let accepted_before_drop =
        harness.submit_started_reply(custody_values.started_reply_submission(
            drop_wait,
            ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
        ));
    assert_eq!(
        accepted_before_drop.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    drop(peer);

    // Transport loss reports AgentConnectionLost for remaining unrevoked wait, and post-close submit
    // returns Handover(NotHandedOver) cleanly.
    let lost_wait = custody
        .wait_ended_event(MacWaitCause::AgentConnectionLost)
        .await;
    assert_eq!(lost_wait, retired_wait);
    let refused = harness.submit_started_reply(custody_values.started_reply_submission(
        retired_wait,
        ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved),
    ));
    assert_eq!(
        refused.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::NotHandedOver)
    );

    client.shutdown().await;
}
