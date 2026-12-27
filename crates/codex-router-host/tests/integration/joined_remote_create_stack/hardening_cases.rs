//! Joined hardening proofs for Fix Pass R2:
//! - H1: D76 `conversation_settings_set` & `conversation_settings_accept` over Model TCP
//!   after BOTH remote Owner create and remote Parent->Delegate create.
//! - H3: Distinct `ServiceId != MachineId`, authoritative `providerEndpoint`, and refusal of
//!   cross-Mac requests that omit `targetMachineId`.
//! - M1: Originating Person WS disconnect before Mac B registers immediately frees the
//!   unconsumed grant so Mac B's `RegisterFleetSession` is refused.

use std::time::Duration;

use central_link_protocol::{
    session_create_rpc::CreateRemoteSessionReply, session_lifecycle_rpc::EndFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, Person,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_contracts::{
    AuthenticatedSessionCreator, McpAuthenticatedCaller, ProviderConversationBackend,
};
use collaboration_protocol::{
    ConversationCreateRequest, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
};
use fleet_identity_protocol::{EndFleetSession, EndSessionTarget, RouterEndCause};
use futures_util::{SinkExt as _, StreamExt as _};
use router_clock::RuntimeClock as _;
use serde_json::{Value, json};
use switchboard_message_system::CentralWorkOutcome;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _};

use super::fixture::{
    MAC_B_OWNER_HUMAN_ID, TwoMacRemoteCreateStack, captured_token_for, post_mcp_http,
};

fn settings_set_call(target: &SessionRef, actor: Value, mode: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "conversation_settings_set",
            "arguments": {
                "target": {
                    "endpoint": {
                        "serviceId": target.endpoint.service_id,
                        "endpointId": target.endpoint.endpoint_id,
                    },
                    "sessionId": target.session_id,
                },
                "actor": actor,
                "setting": "mode",
                "value": mode,
            }
        }
    })
}

fn settings_accept_call(target: &SessionRef, actor: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "conversation_settings_accept",
            "arguments": {
                "target": {
                    "endpoint": {
                        "serviceId": target.endpoint.service_id,
                        "endpointId": target.endpoint.endpoint_id,
                    },
                    "sessionId": target.session_id,
                },
                "actor": actor,
            }
        }
    })
}

fn session_actor_json(target: &SessionRef) -> Value {
    json!({
        "endpoint": {
            "serviceId": target.endpoint.service_id,
            "endpointId": target.endpoint.endpoint_id,
        },
        "sessionId": target.session_id,
    })
}

async fn assert_remote_session_d76_model_tcp(
    mcp_addr: std::net::SocketAddr,
    target: &SessionRef,
    own_bearer: &str,
    recorded_human_actor: &str,
) {
    // 1. Bearerless Model TCP claiming recorded human createdBy/approver -> wrongActor (never succeeds).
    let (status, body) = post_mcp_http(
        mcp_addr,
        None,
        &settings_set_call(target, json!({ "humanId": recorded_human_actor }), "plan"),
    )
    .await;
    assert_eq!(status, 200, "unexpected HTTP status: {body}");
    assert!(
        body.contains("wrongActor"),
        "bearerless Model TCP claiming human creator must be refused with wrongActor: {body}"
    );

    // 2. Bearerless Model TCP claiming the target session -> authenticationRequired.
    let (status, body) = post_mcp_http(
        mcp_addr,
        None,
        &settings_set_call(target, session_actor_json(target), "plan"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        body.contains("authenticationRequired"),
        "bearerless Model TCP settings_set claiming session must fail closed: {body}"
    );

    let (status, body) = post_mcp_http(
        mcp_addr,
        None,
        &settings_accept_call(target, session_actor_json(target)),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        body.contains("authenticationRequired"),
        "bearerless Model TCP settings_accept claiming session must fail closed: {body}"
    );

    // 3. Invalid bearer token -> HTTP 401.
    let (status, _) = post_mcp_http(
        mcp_addr,
        Some("sb_mcp_wrong_token_sentinel"),
        &settings_set_call(target, session_actor_json(target), "plan"),
    )
    .await;
    assert_eq!(status, 401);

    // 4. Session bearer spoofing human creator actor -> callerMismatch.
    let (status, body) = post_mcp_http(
        mcp_addr,
        Some(own_bearer),
        &settings_set_call(target, json!({ "humanId": recorded_human_actor }), "plan"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        body.contains("callerMismatch"),
        "session bearer spoofing human creator must fail with callerMismatch: {body}"
    );

    // 5. Session bearer setting safe mode ("plan") -> succeeds, and accept -> succeeds!
    let (status, body) = post_mcp_http(
        mcp_addr,
        Some(own_bearer),
        &settings_set_call(target, session_actor_json(target), "plan"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        !body.contains("\"isError\":true"),
        "authenticated session setting safe mode must succeed: {body}"
    );
    let (status, body) = post_mcp_http(
        mcp_addr,
        Some(own_bearer),
        &settings_accept_call(target, session_actor_json(target)),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        !body.contains("\"isError\":true"),
        "authenticated session accepting settings must succeed: {body}"
    );

    // 6. Session bearer requesting Owner-only full-access mode ("bypassPermissions") -> wrongActor!
    let (status, body) = post_mcp_http(
        mcp_addr,
        Some(own_bearer),
        &settings_set_call(target, session_actor_json(target), "bypassPermissions"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        body.contains("wrongActor"),
        "session must never grant itself Owner-only bypassPermissions: {body}"
    );
}

#[tokio::test]
async fn remote_created_sessions_enforce_d76_settings_authority_and_reject_missing_target_machine_id()
 {
    let stack = TwoMacRemoteCreateStack::start().await;
    let work_dir = stack.mac_b.root.path();

    // Part 1: Remote Owner-created session on Mac B enforces D76 over Model TCP /mcp/session.
    let owner_reply = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000004001",
            stack.mac_b.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            work_dir,
            "acceptEdits",
            false,
        ))
        .await;
    let CreateRemoteSessionReply::Created {
        target: owner_target,
        provider_endpoint,
        ..
    } = owner_reply
    else {
        panic!("expected Created from Owner Person WS, got {owner_reply:?}");
    };
    let owner_session_ref = SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: provider_endpoint.service_id.try_into().unwrap(),
            endpoint_id: provider_endpoint.endpoint_id.try_into().unwrap(),
        },
        session_id: SessionId::try_from(owner_target.session_id.as_str().to_owned()).unwrap(),
    };
    assert_eq!(owner_session_ref.endpoint, stack.mac_b.endpoint);
    // DA-R5: Mac B records the verified Sign-in Person as creator and approver, never
    // its own configured Owner, although it has one.
    let stored_owner_session = stack
        .mac_b
        .store
        .lock()
        .await
        .session_record(&owner_session_ref)
        .await
        .unwrap()
        .expect("stored remote Owner session record on Mac B");
    let person_label = format!("central-person:{OWNER}");
    let expected_person = ProviderIdentity::try_human(person_label.clone()).unwrap();
    let mac_b_owner = ProviderIdentity::try_human(MAC_B_OWNER_HUMAN_ID.to_owned()).unwrap();
    assert_eq!(stored_owner_session.created_by, expected_person);
    assert_eq!(stored_owner_session.approver, expected_person);
    assert_ne!(stored_owner_session.created_by, mac_b_owner);
    assert_ne!(stored_owner_session.approver, mac_b_owner);

    let owner_session_bearer =
        captured_token_for(&stack.mac_b.capture_path, owner_target.session_id.as_str());
    assert_remote_session_d76_model_tcp(
        stack.mac_b.mcp_addr,
        &owner_session_ref,
        &owner_session_bearer,
        &person_label,
    )
    .await;

    // Part 2: Cross-Mac conversation_create omitting targetMachineId is refused (H3).
    let (parent_ref, parent_central_id, parent_bearer) = stack
        .mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-000000004002",
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let missing_machine_call = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {
            "name": "conversation_create",
            "arguments": {
                "operationId": "019a0000-0000-7000-8000-000000004003",
                "endpoint": {
                    "serviceId": stack.mac_b.endpoint.service_id,
                    "endpointId": "claude-local",
                },
                "workingDirectory": work_dir.to_string_lossy(),
                "access": "workspace-write",
                "mode": "acceptEdits",
                "createdBy": session_actor_json(&parent_ref),
            }
        }
    });
    let (status, body) = post_mcp_http(
        stack.mac_a.mcp_addr,
        Some(&parent_bearer),
        &missing_machine_call,
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        body.contains("targetMachineId"),
        "cross-Mac create omitting targetMachineId must be refused: {body}"
    );

    // Part 3: Remote Parent->Delegate session on Mac B returns Mac B's authoritative ServiceId,
    // resolves directly on Mac B, and enforces D76 over Model TCP /mcp/session.
    let delegate_call = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {
            "name": "conversation_create",
            "arguments": {
                "operationId": "019a0000-0000-7000-8000-000000004004",
                "endpoint": {
                    "serviceId": stack.mac_b.endpoint.service_id,
                    "endpointId": "claude-local",
                },
                "targetMachineId": stack.mac_b.machine_id.as_str(),
                "workingDirectory": work_dir.to_string_lossy(),
                "access": "workspace-write",
                "mode": "acceptEdits",
                "createdBy": session_actor_json(&parent_ref),
            }
        }
    });
    let (status, body) =
        post_mcp_http(stack.mac_a.mcp_addr, Some(&parent_bearer), &delegate_call).await;
    assert_eq!(status, 200, "unexpected HTTP status: {body}");
    let parsed: Value = serde_json::from_str(&body).unwrap();
    let target_json = &parsed["result"]["structuredContent"]["target"];
    let delegate_ref: SessionRef = serde_json::from_value(target_json.clone()).unwrap();
    assert_eq!(
        delegate_ref.endpoint, stack.mac_b.endpoint,
        "returned target must carry Mac B's authoritative ServiceId/EndpointId"
    );
    let delegate_session_id = String::from(delegate_ref.session_id.clone());
    let delegate_bearer = captured_token_for(&stack.mac_b.capture_path, &delegate_session_id);
    assert_remote_session_d76_model_tcp(
        stack.mac_b.mcp_addr,
        &delegate_ref,
        &delegate_bearer,
        &format!("central-parent:{}", parent_central_id.as_str()),
    )
    .await;

    stack.close().await;
}

#[tokio::test]
async fn originating_person_ws_disconnect_frees_unconsumed_grant_before_mac_b_registers() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let work_dir = stack.mac_b.root.path();

    // Pause Mac B right before its RegisterFleetSession(CentralGrant) reaches Central.
    let (arrived, release) = stack
        .mac_b
        .supervisor
        .hold_before_initial_register_for_test()
        .expect("hold hook");

    // Open a raw Owner CLI Person WebSocket so we can cleanly disconnect it mid-flight.
    let now = stack.clock.utc_now().timestamp();
    // Owner CreateSession requires the Owner-only `workspace:joinAny` (DEL-04).
    let mut person = Person::witnessing_owner(ORGANIZATION, now).unwrap();
    person.second_factor_at = Some(now - 30);
    let bearer = client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap();
    let mut ws_req = format!(
        "{}/v1/organizations/{}/ws/cli",
        stack.central.origin().replacen("http://", "ws://", 1),
        stack.central.organization_id.as_str()
    )
    .into_client_request()
    .unwrap();
    ws_req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("switchboard.v1, bearer.{bearer}").parse().unwrap(),
    );
    let (mut person_ws, _) = tokio_tungstenite::connect_async(ws_req).await.unwrap();

    let frame = json!({
        "kind": "callCentral",
        "correlationId": "019a0000-0000-7000-8000-000000005001",
        "request": {
            "call": "createSession",
            "envelope": {
                "target": stack.central.organization_id,
                "body": TwoMacRemoteCreateStack::owner_request(
                    "019a0000-0000-7000-8000-000000005002",
                    stack.mac_b.machine_id.clone(),
                    Some(stack.workspace_a.clone()),
                    work_dir,
                    "acceptEdits",
                    false,
                ),
            }
        }
    });
    person_ws
        .send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();

    // Wait until Central minted the grant and Mac B paused right before RegisterFleetSession.
    arrived
        .await
        .expect("Mac B reached RegisterFleetSession hold");

    // Disconnect ONLY the originating Person WS while Mac B stays connected, and wait for EOF
    // so Central's serve loop completes `deferred_tasks.shutdown().await` and drops the grant!
    person_ws.send(Message::Close(None)).await.unwrap();
    while person_ws.next().await.is_some() {}

    // Release Mac B -> its RegisterFleetSession(CentralGrant) MUST be refused (WrongSecret)
    // and ZERO rows may be committed in actor_machine_sessions!
    let _ = release.send(());

    // Wait for Mac B's subsequent clean Owner create to prove Mac B finished the refused attempt
    // and Central is healthy with only that new session committed.
    let followup = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000005003",
            stack.mac_b.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            work_dir,
            "acceptEdits",
            false,
        ))
        .await;
    let CreateRemoteSessionReply::Created {
        central_session_id: followup_central_id,
        ..
    } = followup
    else {
        panic!("follow-up Owner create must succeed after cancelled grant: {followup:?}");
    };

    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT central_session_id FROM actor_machine_sessions WHERE current_machine_id = ?",
            args: vec![SqlValue::Text(stack.mac_b.machine_id.to_string())],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(
        rows.len(),
        1,
        "cancelled Person WS grant must commit zero sessions; only follow-up may exist: {rows:?}"
    );
    assert_eq!(
        rows[0],
        vec![SqlValue::Text(followup_central_id.to_string())]
    );

    stack.close().await;
}

#[tokio::test]
async fn parent_ended_before_target_register_fences_in_flight_remote_create_grant() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let (parent_ref, parent_central_id, _parent_bearer) = stack
        .mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-000000003001",
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;

    let (arrived, release) = stack
        .mac_b
        .supervisor
        .hold_before_initial_register_for_test()
        .expect("hold hook");

    let parent_creator = AuthenticatedSessionCreator::from_authenticated_caller(
        &McpAuthenticatedCaller::Session(parent_ref.clone()),
    )
    .unwrap();
    let mac_a_supervisor = stack.mac_a.supervisor.clone();
    let mac_b_endpoint = stack.mac_b.endpoint.clone();
    let mac_b_machine_id = stack.mac_b.machine_id.to_string();
    let mac_b_dir = stack.mac_b.root.path().to_string_lossy().into_owned();
    let create_task = tokio::spawn(async move {
        mac_a_supervisor
            .create_remote_from_authenticated_session(
                ConversationCreateRequest {
                    session_kind: None,
                    operation_id: OperationId::try_from(
                        "019a0000-0000-7000-8000-000000003002".to_owned(),
                    )
                    .unwrap(),
                    endpoint: mac_b_endpoint,
                    generation: None,
                    working_directory: ProviderWorkingDirectory::try_from(mac_b_dir).unwrap(),
                    created_by: ProviderIdentity::Session(parent_ref.clone()),
                    approver: ProviderIdentity::Session(parent_ref),
                    requested_policy: ProviderRequestedPolicy {
                        access: RouterAccess::WorkspaceWrite,
                    },
                    settings: Some(ProviderRequestedSettings {
                        mode: Some("acceptEdits".to_owned()),
                        model: None,
                        effort: None,
                        fast: None,
                    }),
                    work_roots: Vec::new(),
                    target_machine_id: Some(mac_b_machine_id),
                    full_access_approval_id: None,
                },
                parent_creator,
                None,
                Duration::from_secs(15),
            )
            .await
    });

    arrived
        .await
        .expect("Mac B reached RegisterFleetSession hold");

    let link_a = stack
        .mac_a
        .mac
        .system
        .central_calls()
        .registered_link()
        .unwrap();
    let ended = stack
        .mac_a
        .mac
        .system
        .central_calls()
        .call_on::<EndFleetSessionRpc>(
            &link_a,
            link_a.enrollment().organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: parent_central_id.clone(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            stack.clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    assert!(matches!(ended, CentralWorkOutcome::Answered(_)));

    let _ = release.send(());
    let outcome = create_task.await.expect("create task joins");
    assert!(
        outcome.is_err(),
        "in-flight remote create grant must be fenced after parent ended: {outcome:?}"
    );

    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let delegate_rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT delegate_session_id FROM actor_delegates WHERE parent_session_id = ?",
            args: vec![SqlValue::Text(parent_central_id.to_string())],
        })
        .await
        .unwrap()
        .rows;
    assert!(
        delegate_rows.is_empty(),
        "fenced create must commit zero delegates"
    );

    stack.close().await;
}
