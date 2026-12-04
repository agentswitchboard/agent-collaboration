//! V11 rows 5 & 8: form turn-binding, session close, connection loss, queue refusal, and no turn-stop on Central cancel/timeout.

use std::sync::atomic::Ordering;

use approval_request_protocol::{HolderEnding, ProviderCancellation};
use provider_session_machines::session_owner::{AuthorizationTarget, DispatchAuthorization};
use serde_json::json;
use switchboard_approval_ports::{
    ApprovalHarnessPort, LocalApprovalRefusal, MacWaitCause, ProviderAskEnding, ReplyHandoverKind,
    ReplyKind, ReplySubmissionKind,
};
use switchboard_harness_contracts::TurnMembership;

use crate::approval_bridge_support::{
    ConnectedWireFixture, SESSION, deterministic_turn_id, setup_connected_client,
};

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

    // 3. Uncarriable number form keeps today's refusal & triggers managed refusal policy!
    peer.send(json!({
        "jsonrpc": "2.0",
        "id": 203,
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "sessionId": SESSION,
            "message": "Number form",
            "requestedSchema": {
                "type": "object",
                "properties": {"count": {"type": "number"}}
            }
        }
    }))
    .await;
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0","id":203,"result":{"action":"cancel"}})
    );
    assert_eq!(custody.admitted.lock().expect("lock").len(), 2);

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
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
    ));
    assert_eq!(
        blocked.kind(),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );

    // Post-submit: once submit_started_reply hands the reply to the real SDK, a second submit
    // cannot undo or double-write (returns SlotGoneBeforeSubmission; peer observes one reply).
    let submitted = harness.submit_started_reply(custody_values.started_reply_submission(
        cancelled_wait.clone(),
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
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
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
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
            ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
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
        ReplyKind::LocalRefusal(LocalApprovalRefusal::NoRoom),
    ));
    assert_eq!(
        refused.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::NotHandedOver)
    );

    client.shutdown().await;
}
