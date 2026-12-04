#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Real local end-to-end proofs for DEL-12 Issue 5:
//! real `TokioWorkspaceHost` Central + real DEL-13 WS link + real `ProviderSessionRegistration`
//! + real `switchboard-approval-custody` + real `acp-client-runtime` with scripted ACP agent.

#[path = "joined_approval_stack/fixture.rs"]
mod fixture;

use std::sync::Arc;

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, OfferedOptionId,
    QuestionAnswer, QuestionAnswerValue, QuestionFieldAnswer, QuestionFieldId,
};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use serde_json::json;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalCustodyService, ClockApprovalIdMint,
};
use switchboard_approval_ports::{SessionBindingCustodyPort, approval_value_builders};
use switchboard_central_link::DialAddress;
use switchboard_message_system::{
    ApprovalLinkBridge, CloseReport, WorkLinkEnrollment, test_support::KnownRecipient,
};
use switchboard_session_registration::ApprovalSessionRecord;
use workspace_ids::RequestId;

use fixture::{AGENT_SESSION, JoinedApprovalStack, UNBOUND_SESSION};

#[tokio::test]
async fn permission_question_and_optional_form_roundtrip_over_real_central_ws_link() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack
        .register_session_with_central(AGENT_SESSION, "01900000-0000-7000-8000-00000000e101")
        .await;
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
            perm_id,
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

    // 2. Cursor question -> real Central -> person decides -> DeliverEnding over real WS -> agent receives exact JSON!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 1002,
            "method": "cursor/ask_question",
            "params": {
                "toolCallId": "tool-e2e-1",
                "title": "Pick target",
                "questions": [{
                    "id": "q-env",
                    "prompt": "Environment?",
                    "options": [
                        {"id": "opt-a", "label": "Alpha"},
                        {"id": "opt-b", "label": "Beta"}
                    ],
                    "allowMultiple": false
                }]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let q_id = waiting[0].request_id.clone();
    let op_2: RequestId = "019f0000-0000-7000-8000-00000000e202".parse().unwrap();
    let outcome = person
        .decide_approval(
            q_id,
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
            form_id,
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

    drop(person);
    stack.close().await;
}

#[tokio::test]
async fn mac_first_turn_stop_agent_cancel_and_session_close_record_owed_stop_on_real_central() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack
        .register_session_with_central(AGENT_SESSION, "01900000-0000-7000-8000-00000000e102")
        .await;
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

    // Re-install lease for agent withdrawal & session close tests.
    let _lease_2 = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 2)
        .expect("turn lease 2");

    // 2. Agent withdraws via $/cancel_request -> Central records AskWithdrawn (and NO reply sent)!
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 2002,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": "tool-stop-1", "title": "Will withdraw", "kind": "execute"},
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
                "toolCall": {"toolCallId": "tool-stop-1", "title": "Will close", "kind": "execute"},
                "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let close_id = waiting[0].request_id.clone();
    stack
        .client
        .owner_approval_bindings()
        .notify_session_closed(AGENT_SESSION);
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
    let _central_session = stack
        .register_session_with_central(AGENT_SESSION, "01900000-0000-7000-8000-00000000e103")
        .await;
    let first_run = stack
        .custody
        .authority()
        .expect("first authority")
        .router_run;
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
    let unbound_nonce: RequestId = "01900000-0000-7000-8000-00000000e199".parse().unwrap();
    let unbound_binding = stack.owner_values.allocate_session_binding(unbound_nonce);
    stack
        .custody
        .register_session_binding(unbound_binding.clone(), stack.session_ref(UNBOUND_SESSION));
    stack
        .acp_attachment
        .register_local_session_binding(UNBOUND_SESSION.to_owned(), unbound_binding);
    let unbound_run = switchboard_harness_contracts::TransportRun {
        incarnation: provider_session_machines::session_owner::OwnerIncarnation(
            uuid::Uuid::from_u128(99),
        ),
        generation: provider_session_machines::SessionGeneration::from_number(1),
    };
    let unbound_turn =
        provider_session_machines::session_turn_machine::TurnId(uuid::Uuid::now_v7());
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
    while !stack.custody.is_ready() {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        stack
            .custody
            .authority()
            .expect("same authority")
            .router_run,
        first_run,
        "reconnect on same holder keeps the exact RouterRunId"
    );

    // Person decides AFTER reconnect -> DeliverEnding reaches agent on the reconnected socket!
    let op_rec: RequestId = "019f0000-0000-7000-8000-00000000e301".parse().unwrap();
    let outcome = person
        .decide_approval(
            rec_id,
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

    // 3. Router restart / replaced holder gets a FRESH RouterRunId and persists zero wait state!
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

    let (h_vals, c_vals, _o_vals) = approval_value_builders();
    let harness_2 = acp_client_runtime::approval_bridge::AcpApprovalHarness::new(Arc::new(h_vals));
    let bridge_2 = ApprovalLinkBridge::new(clock.clone());
    let custody_2 = Arc::new(ApprovalCustodyService::new_awaiting_authority(
        c_vals,
        harness_2,
        bridge_2.clone(),
        ApprovalSessionRecord::default(),
        ClockApprovalIdMint::new(clock.clone()),
    ));
    let cb_2: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> = custody_2.clone();
    bridge_2.attach_callbacks(cb_2);
    let mac_2 = enrolled
        .start_with_events(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            move |events| events.with_approval_link(bridge_2),
        )
        .await;
    while !custody_2.is_ready() {
        tokio::task::yield_now().await;
    }
    let second_run = custody_2.authority().expect("fresh authority").router_run;
    assert_ne!(
        second_run, first_run,
        "restarted Router must mint a fresh RouterRunId"
    );
    assert_eq!(
        custody_2.active_wait_count(),
        0,
        "restarted Router holds zero persisted wait state"
    );

    signin.close().await;
    assert_eq!(mac_2.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
