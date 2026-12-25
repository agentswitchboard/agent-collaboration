#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Real local end-to-end proofs for DEL-12 Issue 5:
//! real `TokioWorkspaceHost` Central + real DEL-13 WS link + real `ProviderSessionRegistration`
//! + real `switchboard-approval-custody` + real `acp-client-runtime` with scripted ACP agent.

#[path = "joined_approval_stack/fixture.rs"]
mod fixture;
#[path = "joined_approval_stack/isolation_cases.rs"]
mod isolation_cases;
#[path = "joined_approval_stack/lane_resume_cases.rs"]
mod lane_resume_cases;
#[path = "joined_approval_stack/long_title_cases.rs"]
mod long_title_cases;
#[path = "joined_approval_stack/v26_approval_custody.rs"]
mod v26_approval_custody;

use std::sync::Arc;

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, OfferedOptionId,
    QuestionAnswer, QuestionAnswerValue, QuestionFieldAnswer, QuestionFieldId,
};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use codex_router_host::compose_approval_core;
use provider_session_machines::session_owner::{AuthorizationTarget, DispatchAuthorization};
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_message_system::{CloseReport, test_support::KnownRecipient};
use switchboard_session_registration::ApprovalSessionRecord;
use workspace_ids::RequestId;

use fixture::{AGENT_SESSION, JoinedApprovalStack, UNBOUND_SESSION, deterministic_turn_id};

#[tokio::test]
async fn permission_question_and_optional_form_roundtrip_over_real_central_ws_link() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");

    // Announce a tool call so permission & cursor/ask_question bind to this turn.
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": AGENT_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tool-e2e-1",
                    "title": "Run check",
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    stack.agent.sync().await;

    let mut person = stack.signin.client();

    // 1. Permission request -> real Central -> person decides option 1 -> DeliverEnding over real WS -> agent receives exact optionId!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 1001,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": "tool-e2e-1", "title": "Run check", "kind": "execute"},
                "options": [
                    {"optionId": "allow-once-exact", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject-once-exact", "name": "Reject once", "kind": "reject_once"}
                ]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let perm_id = waiting[0].request_id.clone();
    let op_1: RequestId = "019f0000-0000-7000-8000-00000000e201".parse().unwrap();
    let outcome = person
        .decide_approval(
            perm_id.clone(),
            op_1,
            Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":1001,"result":{"outcome":{"outcome":"selected","optionId":"allow-once-exact"}}})
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &perm_id).await;

    // Central holds the question's write lock until release. The next person read follows it.
    let central = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let mut question_commit = central
        .runtime()
        .statement_host()
        .hold_before_approval_commit();
    stack
        .agent
        .send(
            serde_json::from_str(include_str!("../support/custom-acp-question.json"))
                .expect("shared Cursor question"),
        )
        .await;
    router_clock::timeout(
        stack.clock.as_ref(),
        std::time::Duration::from_secs(30),
        question_commit.until_held(),
    )
    .await
    .expect("Cursor question reached Central");
    question_commit.release();
    let ApprovalListReply::Page { items, .. } = person
        .list_approvals(ApprovalListFilter::Waiting)
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    let q_id = items.first().unwrap().request_id().clone();
    let op_2: RequestId = "019f0000-0000-7000-8000-00000000e202".parse().unwrap();
    let outcome = person
        .decide_approval(
            q_id.clone(),
            op_2,
            Answer::Question {
                answer: QuestionAnswer::Answered {
                    fields: vec![QuestionFieldAnswer {
                        field_id: QuestionFieldId::new(1).unwrap(),
                        value: QuestionAnswerValue::SelectedOptions {
                            selected_option_ids: vec![OfferedOptionId::new(2).unwrap()],
                        },
                    }],
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":1002,"result":{"outcome":{"outcome":"answered","answers":[{"questionId":"q-env","selectedOptionIds":["opt-b"]}]}}})
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &q_id).await;

    // 3. All-optional session form answered empty -> real Central -> agent receives {"action":"accept","content":{}}!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 1003,
            "method": "elicitation/create",
            "params": {
                "mode": "form",
                "sessionId": AGENT_SESSION,
                "message": "Optional notes",
                "requestedSchema": {
                    "type": "object",
                    "properties": {"note": {"type": "string"}}
                }
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let form_id = waiting[0].request_id.clone();
    let op_3: RequestId = "019f0000-0000-7000-8000-00000000e203".parse().unwrap();
    let outcome = person
        .decide_approval(
            form_id.clone(),
            op_3,
            Answer::Question {
                answer: QuestionAnswer::Answered { fields: Vec::new() },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":1003,"result":{"action":"accept","content":{}}})
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &form_id).await;

    drop(person);
    stack.close().await;
}

#[tokio::test]
async fn mac_first_turn_stop_agent_cancel_and_session_close_record_owed_stop_on_real_central() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let lease_1 = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease 1");
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": AGENT_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tool-stop-1",
                    "title": "Stop test",
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    stack.agent.sync().await;

    let mut person = stack.signin.client();

    // 1. Turn stop before Central decides -> agent gets cancelled AND Central records TurnStopped!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 2001,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": "tool-stop-1", "title": "Will stop", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let turn_stop_id = waiting[0].request_id.clone();
    let cancel_auth = DispatchAuthorization {
        incarnation: stack.run.incarnation,
        run: stack.run.generation,
        input_id: session_event_model::InputId::try_from("input-joined-cancel-1".to_owned())
            .expect("valid input id"),
        authorization_seq: 1,
        target: AuthorizationTarget::ExistingTurn { turn: stack.turn },
    };
    let _drain = stack
        .client
        .owner_approval_bindings()
        .begin_cancel(AGENT_SESSION, &cancel_auth)
        .expect("explicit turn cancel");
    drop(lease_1);
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":2001,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    let wire = JoinedApprovalStack::wait_approval_ended_json(&mut person, &turn_stop_id).await;
    assert_eq!(wire["state"]["ending"]["kind"], "standing");
    assert_eq!(wire["state"]["ending"]["ending"]["kind"], "cancelled");
    assert_eq!(
        wire["state"]["ending"]["ending"]["reason"]["kind"],
        "stopped"
    );
    assert_eq!(
        wire["state"]["ending"]["ending"]["reason"]["cause"],
        "turnStopped"
    );

    // End turn_1 and start a fresh turn_2 for agent withdrawal & session close tests.
    let turn_2 = fixture::deterministic_turn_id(2);
    stack.client.owner_wire().apply_membership(
        stack.run.incarnation,
        switchboard_harness_contracts::TurnMembership::End {
            run: stack.run.generation,
            turn: stack.turn,
        },
    );
    stack.client.owner_wire().apply_membership(
        stack.run.incarnation,
        switchboard_harness_contracts::TurnMembership::ObservedEligible {
            run: stack.run.generation,
            turn: turn_2,
        },
    );
    let _lease_2 = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, turn_2, 2)
        .expect("turn lease 2");
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": AGENT_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tool-stop-2",
                    "title": "Stop test 2",
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    stack.agent.sync().await;

    // 2. Agent withdraws via $/cancel_request -> Central records AskWithdrawn (and NO reply sent)!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 2002,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": "tool-stop-2", "title": "Will withdraw", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let withdraw_id = waiting[0].request_id.clone();
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "$/cancel_request",
            "params": {"requestId": 2002}
        }))
        .await;
    let wire = JoinedApprovalStack::wait_approval_ended_json(&mut person, &withdraw_id).await;
    assert_eq!(wire["state"]["ending"]["kind"], "standing");
    assert_eq!(wire["state"]["ending"]["ending"]["kind"], "cancelled");
    assert_eq!(
        wire["state"]["ending"]["ending"]["reason"]["kind"],
        "stopped"
    );
    assert_eq!(
        wire["state"]["ending"]["ending"]["reason"]["cause"],
        "askWithdrawn"
    );

    // 3. Session closed -> agent gets cancelled AND Central records SessionClosed!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 2003,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": "tool-stop-2", "title": "Will close", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let close_id = waiting[0].request_id.clone();
    stack
        .client
        .owner_approval_bindings()
        .notify_session_closed_for_run(AGENT_SESSION, stack.run.incarnation, stack.run.generation);
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":2003,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    let wire = JoinedApprovalStack::wait_approval_ended_json(&mut person, &close_id).await;
    assert_eq!(wire["state"]["ending"]["kind"], "standing");
    assert_eq!(wire["state"]["ending"]["ending"]["kind"], "cancelled");
    assert_eq!(
        wire["state"]["ending"]["ending"]["reason"]["kind"],
        "stopped"
    );
    assert_eq!(
        wire["state"]["ending"]["ending"]["reason"]["cause"],
        "sessionClosed"
    );

    drop(person);
    stack.close().await;
}

#[tokio::test]
async fn reconnect_preserves_waits_and_replaced_holder_gets_fresh_run_and_unbound_refuses() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let first_run = JoinedApprovalStack::wait_ready_router_run(&stack.core.link_bridge).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": AGENT_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tool-rec-1",
                    "title": "Reconnect test",
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    stack.agent.sync().await;

    let mut person = stack.signin.client();

    // 1. Unregistered Central session refuses locally with zero stand-ins and sends nothing to Central!
    let unbound_target = stack.session_ref(UNBOUND_SESSION);
    stack
        .owner_bindings
        .bind_session(&unbound_target, UNBOUND_SESSION.to_owned());
    let unbound_run = switchboard_harness_contracts::TransportRun {
        incarnation: provider_session_machines::session_owner::OwnerIncarnation(
            uuid::Uuid::from_u128(99),
        ),
        generation: provider_session_machines::SessionGeneration::from_number(1),
    };
    let unbound_turn = deterministic_turn_id(99);
    let wire = stack.client.owner_wire();
    wire.open_route(unbound_run, UNBOUND_SESSION.to_owned());
    assert!(wire.activate_route(unbound_run));
    wire.apply_membership(
        unbound_run.incarnation,
        switchboard_harness_contracts::TurnMembership::ObservedEligible {
            run: unbound_run.generation,
            turn: unbound_turn,
        },
    );
    let _unbound_lease = stack
        .client
        .owner_approval_bindings()
        .install(UNBOUND_SESSION.to_owned(), unbound_run, unbound_turn, 99)
        .expect("unbound lease");
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 3000,
            "method": "session/request_permission",
            "params": {
                "sessionId": UNBOUND_SESSION,
                "toolCall": {"toolCallId": "tool-unbound", "title": "Unbound", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":3000,"result":{"outcome":{"outcome":"cancelled"}}})
    );
    let ApprovalListReply::Page { items, .. } = person
        .list_approvals(ApprovalListFilter::Waiting)
        .await
        .unwrap();
    assert!(
        items.is_empty(),
        "unbound session must never raise to Central"
    );

    // 2. Raise a real permission, then force a physical socket retirement & reconnect on the SAME holder!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 3001,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": "tool-rec-1", "title": "Survives reconnect", "kind": "execute"},
                "options": [{"optionId": "allow-after-rec", "name": "Allow once", "kind": "allow_once"}]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let rec_id = waiting[0].request_id.clone();

    // Force physical socket retirement while wait is open; LinkDriver reconnects with SAME router_run!
    let calls = stack.mac.system.central_calls();
    let prev_link = calls.registered_link().unwrap();
    let checkpoint = stack.clock.wait_checkpoint();
    calls.request_retirement(&prev_link);
    let next_link = calls.next_registered_link(Some(&prev_link));
    tokio::pin!(next_link);
    let mut seen_waits = checkpoint;
    let reconnected = loop {
        tokio::select! {
            biased;
            resolved = &mut next_link => break resolved,
            () = tokio::task::yield_now() => {
                let regs = stack.clock.wait_registrations_since(seen_waits);
                if !regs.is_empty() {
                    seen_waits += regs.len();
                    let _ = stack.clock.advance(std::time::Duration::from_secs(2));
                }
            }
        }
    };
    assert!(
        matches!(reconnected, Some(Ok(ref link)) if link != &prev_link),
        "LinkDriver must reconnect onto a fresh physical connection"
    );
    let reconnected_run = JoinedApprovalStack::wait_ready_router_run(&stack.core.link_bridge).await;
    assert_eq!(
        reconnected_run, first_run,
        "reconnect on same holder keeps the exact RouterRunId"
    );

    // Person decides AFTER reconnect -> DeliverEnding reaches agent on the reconnected socket
    // AND Central records Delivery::ReceivedByHolder!
    let op_rec: RequestId = "019f0000-0000-7000-8000-00000000e301".parse().unwrap();
    let outcome = person
        .decide_approval(
            rec_id.clone(),
            op_rec,
            Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":3001,"result":{"outcome":{"outcome":"selected","optionId":"allow-after-rec"}}})
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &rec_id).await;

    // 3. Router restart / replaced holder gets a FRESH RouterRunId via shipped compose_approval_core!
    drop(person);
    let dial = DialAddress::test_loopback(
        &stack
            .central
            .url(stack.central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let enrolled = stack.enrolled;
    let central = stack.central;
    let clock = stack.clock;
    let signin = stack.signin;
    stack.client.shutdown().await;
    assert_eq!(stack.mac.system.close().await, CloseReport::Closed);

    // The restarted Router reopens the same session log and repairs what the first run left open.
    let session_log_2 = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &central.root_path().join("mac-session-log.sqlite"),
        clock.clone(),
    )
    .await
    .unwrap();
    let core_2 = compose_approval_core(
        clock.clone(),
        ApprovalSessionRecord::default(),
        session_log_2,
        codex_router_host::ApprovalLogEffects::default(),
    );
    let bridge_2 = core_2.link_bridge.clone();
    let mac_2 = enrolled
        .start_with_events(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            move |events| events.with_approval_link(bridge_2),
        )
        .await;
    let second_run = JoinedApprovalStack::wait_ready_router_run(&core_2.link_bridge).await;
    assert_ne!(
        second_run, first_run,
        "restarted Router must mint a fresh RouterRunId"
    );

    signin.close().await;
    assert_eq!(mac_2.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
