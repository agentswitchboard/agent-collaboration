//! Real-Central proofs for multi-endpoint session-ID isolation (F01) and replaced-holder
//! outstanding-wait isolation through shipped Host `compose_approval_core` and `SessionOwnerApprovalBindings`.

use std::sync::Arc;

use approval_request_protocol::{Answer, ApprovalDecideReply, ApprovalReadReply, OfferedOptionId};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use codex_router_host::compose_approval_core;
use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_harness_contracts::{TransportRun, TurnMembership};
use switchboard_message_system::{CloseReport, test_support::KnownRecipient};
use switchboard_session_registration::ApprovalSessionRecord;
use workspace_ids::RequestId;

use super::fixture::{JoinedApprovalStack, deterministic_turn_id};

const SHARED_PROVIDER_SESSION: &str = "shared-provider-session-id";

#[tokio::test]
async fn multi_endpoint_duplicate_session_id_and_replaced_holder_outstanding_wait_isolation() {
    let mut stack = JoinedApprovalStack::start().await;
    let first_run = JoinedApprovalStack::wait_ready_router_run(&stack.core.link_bridge).await;

    // Endpoint A ("claude-local") uses stack.owner_bindings + stack.client.
    let target_a = stack.session_ref_for_endpoint("claude-local", SHARED_PROVIDER_SESSION);
    let central_a = stack
        .register_target_with_central(target_a.clone(), SHARED_PROVIDER_SESSION)
        .await;
    stack
        .owner_bindings
        .bind_session(&target_a, SHARED_PROVIDER_SESSION.to_owned());

    let run_a = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(201)),
        generation: SessionGeneration::from_number(1),
    };
    let turn_a = deterministic_turn_id(201);
    stack
        .client
        .owner_wire()
        .open_route(run_a, SHARED_PROVIDER_SESSION.to_owned());
    assert!(stack.client.owner_wire().activate_route(run_a));
    stack.client.owner_wire().apply_membership(
        run_a.incarnation,
        TurnMembership::ObservedEligible {
            run: run_a.generation,
            turn: turn_a,
        },
    );
    let _lease_a = stack
        .client
        .owner_approval_bindings()
        .install(SHARED_PROVIDER_SESSION.to_owned(), run_a, turn_a, 201)
        .expect("lease A");

    // Endpoint B ("cursor-local") gets its own endpoint-scoped attachment + SessionOwnerApprovalBindings
    // sharing the exact same shipped ComposedApprovalCore, and binds the SAME provider_session_id
    // (unregistered on Central for cursor-local) AFTER Endpoint A!
    // Without per-endpoint isolation, binding Endpoint B would overwrite Endpoint A's binding.
    let (owner_bindings_b, attachment_b) =
        JoinedApprovalStack::build_endpoint_bindings(&stack.core, stack.clock.clone());
    let (client_b, mut agent_b) =
        JoinedApprovalStack::connect_acp_client(stack.clock.clone(), attachment_b).await;
    let target_b_same_id = stack.session_ref_for_endpoint("cursor-local", SHARED_PROVIDER_SESSION);
    owner_bindings_b.bind_session(&target_b_same_id, SHARED_PROVIDER_SESSION.to_owned());

    let run_b = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(202)),
        generation: SessionGeneration::from_number(1),
    };
    let turn_b = deterministic_turn_id(202);
    client_b
        .owner_wire()
        .open_route(run_b, SHARED_PROVIDER_SESSION.to_owned());
    assert!(client_b.owner_wire().activate_route(run_b));
    client_b.owner_wire().apply_membership(
        run_b.incarnation,
        TurnMembership::ObservedEligible {
            run: run_b.generation,
            turn: turn_b,
        },
    );
    let _lease_b = client_b
        .owner_approval_bindings()
        .install(SHARED_PROVIDER_SESSION.to_owned(), run_b, turn_b, 202)
        .expect("lease B");

    // Endpoint B also opens a separately registered Cursor session so both endpoints are active on Central.
    let target_b_reg = stack.session_ref_for_endpoint("cursor-local", "cursor-owned-session");
    let central_b = stack
        .register_target_with_central(target_b_reg.clone(), "cursor-owned-session")
        .await;
    assert_ne!(
        central_a, central_b,
        "distinct endpoints must register distinct Central sessions"
    );
    owner_bindings_b.bind_session(&target_b_reg, "cursor-owned-session".to_owned());
    let run_b_reg = TransportRun {
        incarnation: OwnerIncarnation(uuid::Uuid::from_u128(203)),
        generation: SessionGeneration::from_number(1),
    };
    let turn_b_reg = deterministic_turn_id(203);
    client_b
        .owner_wire()
        .open_route(run_b_reg, "cursor-owned-session".to_owned());
    assert!(client_b.owner_wire().activate_route(run_b_reg));
    client_b.owner_wire().apply_membership(
        run_b_reg.incarnation,
        TurnMembership::ObservedEligible {
            run: run_b_reg.generation,
            turn: turn_b_reg,
        },
    );
    let _lease_b_reg = client_b
        .owner_approval_bindings()
        .install(
            "cursor-owned-session".to_owned(),
            run_b_reg,
            turn_b_reg,
            203,
        )
        .expect("lease B reg");

    // 1. Endpoint B asking on SHARED_PROVIDER_SESSION must refuse locally (cannot hijack Endpoint A's
    // Central session) AND must not overwrite Endpoint A's live binding!
    agent_b
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": SHARED_PROVIDER_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tool-ep-b-dup",
                    "title": "Duplicate ID on B",
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    agent_b.sync().await;
    agent_b
        .send(json!({
            "jsonrpc": "2.0",
            "id": 4000,
            "method": "session/request_permission",
            "params": {
                "sessionId": SHARED_PROVIDER_SESSION,
                "toolCall": {"toolCallId": "tool-ep-b-dup", "title": "Duplicate ID on B", "kind": "execute"},
                "options": [{"optionId": "allow-dup", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    assert_eq!(
        agent_b.read().await,
        json!({"jsonrpc":"2.0","id":4000,"result":{"outcome":{"outcome":"cancelled"}}})
    );

    // 2. Endpoint A (still using SHARED_PROVIDER_SESSION) and Endpoint B's registered session both
    // route cleanly to their own distinct Central sessions without interfering!
    for (agent, sess_id, tool_id, ask_id, title, opt_id) in [
        (
            &mut stack.agent,
            SHARED_PROVIDER_SESSION,
            "tool-ep-a",
            4001,
            "Endpoint A ask",
            "allow-a",
        ),
        (
            &mut agent_b,
            "cursor-owned-session",
            "tool-ep-b",
            4002,
            "Endpoint B ask",
            "allow-b",
        ),
    ] {
        agent
            .send(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sess_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": tool_id,
                        "title": title,
                        "kind": "execute",
                        "status": "pending"
                    }
                }
            }))
            .await;
        agent.sync().await;
        agent
            .send(json!({
                "jsonrpc": "2.0",
                "id": ask_id,
                "method": "session/request_permission",
                "params": {
                    "sessionId": sess_id,
                    "toolCall": {"toolCallId": tool_id, "title": title, "kind": "execute"},
                    "options": [{"optionId": opt_id, "name": "Allow", "kind": "allow_once"}]
                }
            }))
            .await;
    }

    let mut person = stack.signin.client();
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 2).await;
    let mut id_a = None;
    let mut id_b = None;
    for summary in &waiting {
        let view = match person
            .read_approval(summary.request_id.clone())
            .await
            .unwrap()
        {
            ApprovalReadReply::Request { view } => Some(view),
            ApprovalReadReply::NotVisible {} => None,
        }
        .expect("waiting approval must be visible");
        let wire = serde_json::to_value(&view).unwrap();
        let title = wire["offer"]["title"].as_str();
        if title == Some("Endpoint A ask") {
            id_a = Some(summary.request_id.clone());
        } else if title == Some("Endpoint B ask") {
            id_b = Some(summary.request_id.clone());
        }
    }
    let id_a = id_a.expect("Endpoint A ask must route to Central session A without collision");
    let id_b = id_b.expect("Endpoint B ask must route to Central session B without collision");

    for (req_id, op_raw) in [
        (&id_a, "019f0000-0000-7000-8000-00000000e401"),
        (&id_b, "019f0000-0000-7000-8000-00000000e402"),
    ] {
        let op: RequestId = op_raw.parse().unwrap();
        let outcome = person
            .decide_approval(
                req_id.clone(),
                op,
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
    }

    assert_eq!(
        stack.agent.read().await,
        json!({"jsonrpc":"2.0","id":4001,"result":{"outcome":{"outcome":"selected","optionId":"allow-a"}}})
    );
    assert_eq!(
        agent_b.read().await,
        json!({"jsonrpc":"2.0","id":4002,"result":{"outcome":{"outcome":"selected","optionId":"allow-b"}}})
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &id_a).await;
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &id_b).await;

    // Now leave one wait STILL OUTSTANDING on Holder 1, shut down Holder 1, and start Holder 2.
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": 4003,
            "method": "session/request_permission",
            "params": {
                "sessionId": SHARED_PROVIDER_SESSION,
                "toolCall": {"toolCallId": "tool-ep-a", "title": "Left outstanding across restart", "kind": "execute"},
                "options": [{"optionId": "allow-old", "name": "Allow", "kind": "allow_once"}]
            }
        }))
        .await;
    let outstanding = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let old_wait_id = outstanding[0].request_id.clone();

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
    // Close Holder 1's Central link FIRST (fencing waits locally with zero Stops sent) before
    // tearing down local ACP clients, so old_wait_id stays Waiting on Central until Holder 2 registers.
    assert_eq!(stack.mac.system.close().await, CloseReport::Closed);
    client_b.shutdown().await;
    stack.client.shutdown().await;

    let before_view = match person.read_approval(old_wait_id.clone()).await.unwrap() {
        ApprovalReadReply::Request { view } => Some(view),
        ApprovalReadReply::NotVisible {} => None,
    }
    .expect("old_wait_id must remain readable before Holder 2 registers");
    let before_wire = serde_json::to_value(&before_view).unwrap();
    assert_eq!(
        before_wire["state"]["kind"], "waiting",
        "old_wait_id must still be Waiting at Central before Holder 2 registers: {before_wire}"
    );

    // Holder 2 starts via shipped compose_approval_core with a fresh RouterRunId and empty state.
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
    assert_ne!(second_run, first_run);

    let (_bindings_2, attachment_2) =
        JoinedApprovalStack::build_endpoint_bindings(&core_2, clock.clone());
    let (client_2, mut agent_2) =
        JoinedApprovalStack::connect_acp_client(clock.clone(), attachment_2).await;

    // Registering Holder 2's fresh RouterRunId on Central supersedes Holder 1's run, so Central
    // already ended old_wait_id and refuses a late person decision with AlreadyEnded; Holder 2's
    // ACP client receives ZERO reply and Central NEVER records Delivery::ReceivedByHolder!
    let op_old: RequestId = "019f0000-0000-7000-8000-00000000e403".parse().unwrap();
    let outcome = person
        .decide_approval(
            old_wait_id.clone(),
            op_old,
            Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            ApprovalDecisionOutcome::Reply(ApprovalDecideReply::TooLate {})
        ),
        "superseding Holder 1 with Holder 2's fresh RouterRunId must end old_wait_id at Central: {outcome:?}"
    );

    agent_2.sync().await;
    let view = match person.read_approval(old_wait_id).await.unwrap() {
        ApprovalReadReply::Request { view } => Some(view),
        ApprovalReadReply::NotVisible {} => None,
    }
    .expect("ended approval must remain readable");
    let wire = serde_json::to_value(&view).unwrap();
    assert_eq!(wire["state"]["kind"], "ended");
    assert_ne!(
        wire["state"]["delivery"]["kind"], "receivedByHolder",
        "replaced holder must never acknowledge or receive an old run's ending: {wire}"
    );

    drop(person);
    client_2.shutdown().await;
    signin.close().await;
    assert_eq!(mac_2.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
