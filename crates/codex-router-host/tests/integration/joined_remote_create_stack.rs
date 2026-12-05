//! Two-Mac + real Tokio Central + real Person WS + real Hop 1 MCP + real ACP E2E proof
//! for Goal #2 (Cross-Mac `CreateSession` over Central `CallMac`, #487).

#[path = "joined_remote_create_stack/fixture.rs"]
mod fixture;

use std::time::Duration;

use central_link_protocol::{
    session_create_rpc::{CreateRemoteSessionRefusal, CreateRemoteSessionReply},
    session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc},
};
use central_storage::{SqlValue, Statement};
use collaboration_contracts::{
    AuthenticatedSessionCreator, McpAuthenticatedCaller, McpTokenAuthOutcome,
    ProviderConversationBackend, SessionMcpTokenAuthenticator,
};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationCreateRequest, EndpointRef, OperationId,
    ProviderIdentity, ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory,
    RouterAccess, SessionId, SessionRef,
};
use fleet_identity_protocol::{
    EndFleetSession, EndSessionTarget, HarnessKind, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionCreateGrant, SessionCreator,
    SessionKind,
};
use router_clock::RuntimeClock as _;
use serde_json::json;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_store::ProviderRegistrationState;
use workspace_ids::{MachineId, WorkspaceId};

use fixture::{TwoMacRemoteCreateStack, captured_token_for, post_mcp_http};

#[tokio::test]
async fn owner_person_ws_creates_session_on_target_mac_b_and_enforces_refusals() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let work_dir = stack.mac_b.root.path();

    // Case 1a: Signed-in Owner creates a session on Target Mac B via Central CallMac.
    let reply = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000001001",
            stack.mac_b.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            work_dir,
            "acceptEdits",
            false,
        ))
        .await;
    let CreateRemoteSessionReply::Created {
        target,
        central_session_id,
    } = reply
    else {
        panic!("expected Created from Owner Person WS, got {reply:?}");
    };
    assert_eq!(target.machine_id, stack.mac_b.machine_id);
    assert!(target.session_id.as_str().starts_with("remote-claude-"));

    // Verify Mac B sealed the session secret in SQLite & bound a real Hop 1 MCP token.
    let local_ref = SessionRef {
        endpoint: stack.mac_b.endpoint.clone(),
        session_id: SessionId::try_from(target.session_id.as_str().to_owned()).unwrap(),
    };
    let state = stack
        .mac_b
        .store
        .lock()
        .await
        .provider_registration_state(&local_ref)
        .await
        .unwrap();
    assert!(matches!(
        state,
        Some(ProviderRegistrationState::Registered { binding, .. })
            if binding.central_session_id == central_session_id
    ));
    let bearer = captured_token_for(&stack.mac_b.capture_path, target.session_id.as_str());
    assert_eq!(
        stack.mac_b.mcp_tokens.authenticate(&bearer),
        McpTokenAuthOutcome::Authenticated(local_ref)
    );

    // Case 1b: Full-access bypassPermissions is refused fail-closed on Central.
    let bypass = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000001002",
            stack.mac_b.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            work_dir,
            "bypassPermissions",
            false,
        ))
        .await;
    assert_eq!(
        bypass,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::FullAccessForbidden {},
        }
    );

    // Case 1c: Owner passing delegate: true -> CallerMismatch.
    let mismatch = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000001003",
            stack.mac_b.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            work_dir,
            "acceptEdits",
            true,
        ))
        .await;
    assert_eq!(
        mismatch,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::CallerMismatch {},
        }
    );

    // Case 1d: Unallowed workspace -> WorkspaceNotAllowed.
    let unallowed_ws: WorkspaceId = "019a0000-0000-7000-8000-000000009991".parse().unwrap();
    stack.seed_workspace(&unallowed_ws, None).await;
    let not_allowed = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000001004",
            stack.mac_b.machine_id.clone(),
            Some(unallowed_ws),
            work_dir,
            "acceptEdits",
            false,
        ))
        .await;
    assert_eq!(
        not_allowed,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::WorkspaceNotAllowed {},
        }
    );

    // Case 1e: Enrolled & workspace-allowed offline target Mac -> MachineOffline.
    let offline_mac: MachineId = "019a0000-0000-7000-8000-000000009992".parse().unwrap();
    let _ = stack
        .central
        .grant_machine(offline_mac.as_str(), "019f0000-0000-7000-8000-00000000cc92")
        .await
        .unwrap();
    stack
        .central
        .allow_session_workspace(offline_mac.as_str())
        .await
        .unwrap();
    let offline = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000001005",
            offline_mac,
            Some(stack.workspace_a.clone()),
            work_dir,
            "acceptEdits",
            false,
        ))
        .await;
    assert_eq!(
        offline,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::MachineOffline {},
        }
    );

    // Case 1f: Replaying an already-used operationId on Mac B must be REFUSED (never returns earlier session).
    let reused_op = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            "019a0000-0000-7000-8000-000000001001",
            stack.mac_b.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            work_dir,
            "acceptEdits",
            false,
        ))
        .await;
    assert!(
        matches!(
            reused_op,
            CreateRemoteSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::ExecutionFailed { .. }
            }
        ),
        "reused operationId must be refused instead of projecting an earlier session: {reused_op:?}"
    );

    stack.close().await;
}

#[tokio::test]
async fn live_parent_on_mac_a_creates_remote_delegate_on_mac_b_and_enforces_security() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let (parent_ref, parent_central_id, parent_bearer) = stack
        .mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-000000002001",
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;

    let remote_create_call = |op_id: &str, mode: &str, workspace_id: Option<&WorkspaceId>| {
        let mut args = json!({
            "operationId": op_id,
            "endpoint": {
                "serviceId": stack.mac_b.machine_id.as_str(),
                "endpointId": "claude-local",
            },
            "workingDirectory": stack.mac_b.root.path().to_string_lossy(),
            "access": "workspace-write",
            "mode": mode,
            "createdBy": {
                "endpoint": {
                    "serviceId": parent_ref.endpoint.service_id,
                    "endpointId": parent_ref.endpoint.endpoint_id,
                },
                "sessionId": parent_ref.session_id,
            },
        });
        if let Some(ws) = workspace_id {
            args["workspaceId"] = json!(ws.as_str());
        }
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "conversation_create",
                "arguments": args,
            }
        })
    };

    // Case 2a: Unproven caller targeting Mac B fails closed with authenticationRequired.
    let (status, body) = post_mcp_http(
        stack.mac_a.mcp_addr,
        None,
        &remote_create_call("019a0000-0000-7000-8000-000000002002", "acceptEdits", None),
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        body.contains("authenticationRequired"),
        "unproven remote create must fail closed: {body}"
    );

    // Case 2b: Authenticated Live Parent on Mac A creates Delegate on Mac B via Hop 1 MCP -> Central CallMac.
    let (status, body) = post_mcp_http(
        stack.mac_a.mcp_addr,
        Some(&parent_bearer),
        &remote_create_call("019a0000-0000-7000-8000-000000002003", "acceptEdits", None),
    )
    .await;
    assert_eq!(status, 200, "unexpected HTTP status: {body}");
    assert!(
        body.contains("remote-claude-"),
        "expected remote created target on Mac B: {body}"
    );
    assert!(
        body.contains(stack.mac_b.machine_id.as_str()),
        "expected Mac B machine ID in created target: {body}"
    );

    // Verify Central DB recorded actor_delegates linking Delegate on Mac B -> Parent on Mac A.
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
            sql: "SELECT s.central_session_id, s.machine_id, s.agent_session_id, d.parent_session_id \
                  FROM actor_machine_sessions s \
                  JOIN actor_delegates d ON d.delegate_session_id = s.central_session_id \
                  WHERE d.parent_session_id = ?",
            args: vec![SqlValue::Text(parent_central_id.to_string())],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(delegate_rows.len(), 1);
    let [
        SqlValue::Text(delegate_central_id),
        SqlValue::Text(delegate_machine),
        SqlValue::Text(delegate_agent_session),
        SqlValue::Text(recorded_parent),
    ] = delegate_rows[0].as_slice()
    else {
        panic!("unexpected delegate row shape");
    };
    assert_eq!(delegate_machine, stack.mac_b.machine_id.as_str());
    assert_eq!(recorded_parent, parent_central_id.as_str());

    // Verify Delegate on Mac B has sealed secret + Hop 1 MCP token.
    let delegate_ref = SessionRef {
        endpoint: stack.mac_b.endpoint.clone(),
        session_id: SessionId::try_from(delegate_agent_session.clone()).unwrap(),
    };
    let delegate_token = captured_token_for(&stack.mac_b.capture_path, delegate_agent_session);
    assert_eq!(
        stack.mac_b.mcp_tokens.authenticate(&delegate_token),
        McpTokenAuthOutcome::Authenticated(delegate_ref.clone())
    );
    let delegate_state = stack
        .mac_b
        .store
        .lock()
        .await
        .provider_registration_state(&delegate_ref)
        .await
        .unwrap();
    assert!(matches!(
        delegate_state,
        Some(ProviderRegistrationState::Registered { binding, .. })
            if binding.central_session_id.as_str() == delegate_central_id
    ));

    // Case 2c: Delegate-of-delegate on Mac B trying to create on Mac A -> ParentIsDelegate refusal!
    let delegate_creator = AuthenticatedSessionCreator::from_authenticated_caller(
        &McpAuthenticatedCaller::Session(delegate_ref.clone()),
    )
    .unwrap();
    let nested = stack
        .mac_b
        .supervisor
        .create_remote_from_authenticated_session(
            ConversationCreateRequest {
                operation_id: OperationId::try_from(
                    "019a0000-0000-7000-8000-000000002004".to_owned(),
                )
                .unwrap(),
                endpoint: EndpointRef {
                    service_id: stack.mac_a.endpoint.service_id.clone(),
                    endpoint_id: stack.mac_a.endpoint.endpoint_id.clone(),
                },
                generation: None,
                working_directory: ProviderWorkingDirectory::try_from(
                    stack.mac_a.root.path().to_string_lossy().into_owned(),
                )
                .unwrap(),
                created_by: ProviderIdentity::Session(delegate_ref.clone()),
                approver: ProviderIdentity::Session(delegate_ref),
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
            },
            delegate_creator,
            None,
            Duration::from_secs(15),
        )
        .await;
    let err = nested.expect_err("delegate must not create another delegate");
    assert!(
        String::from(err.message).contains("delegate"),
        "expected delegate refusal message"
    );

    // Case 2d: Cross-workspace delegate refused without bilateral collaboration, then succeeds once added!
    let ws_b: WorkspaceId = "019a0000-0000-7000-8000-000000008802".parse().unwrap();
    stack
        .seed_workspace(&ws_b, Some(&stack.mac_b.machine_id))
        .await;
    let parent_creator = AuthenticatedSessionCreator::from_authenticated_caller(
        &McpAuthenticatedCaller::Session(parent_ref.clone()),
    )
    .unwrap();
    let cross_ws_request = |op: &str| ConversationCreateRequest {
        operation_id: OperationId::try_from(op.to_owned()).unwrap(),
        endpoint: stack.mac_b.endpoint.clone(),
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(
            stack.mac_b.root.path().to_string_lossy().into_owned(),
        )
        .unwrap(),
        created_by: ProviderIdentity::Session(parent_ref.clone()),
        approver: ProviderIdentity::Session(parent_ref.clone()),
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
    };
    let denied_cross = stack
        .mac_a
        .supervisor
        .create_remote_from_authenticated_session(
            cross_ws_request("019a0000-0000-7000-8000-000000002005"),
            parent_creator.clone(),
            Some(ws_b.clone()),
            Duration::from_secs(15),
        )
        .await
        .expect_err("cross-workspace without collaboration must fail");
    assert!(
        String::from(denied_cross.message).contains("collaboration"),
        "expected collaboration refusal"
    );

    stack.seed_collaboration(&stack.workspace_a, &ws_b).await;
    let allowed_cross = stack
        .mac_a
        .supervisor
        .create_remote_from_authenticated_session(
            cross_ws_request("019a0000-0000-7000-8000-000000002006"),
            parent_creator,
            Some(ws_b),
            Duration::from_secs(15),
        )
        .await
        .expect("cross-workspace delegate must succeed with bilateral collaboration");
    assert!(matches!(
        allowed_cross,
        ConversationCreateOutcome::Created { .. }
    ));

    // Case 2e: Forged CentralGrant directly on Mac B -> WrongSecret.
    let link_b = stack
        .mac_b
        .mac
        .system
        .central_calls()
        .registered_link()
        .unwrap();
    let forged = stack
        .mac_b
        .mac
        .system
        .central_calls()
        .call_on::<RegisterFleetSessionRpc>(
            &link_b,
            link_b.enrollment().organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: "forged-session".parse().unwrap(),
                workspace_id: Some(stack.workspace_a.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::CentralGrant {
                    grant: SessionCreateGrant::from_bytes(&[0xEE; 32]),
                },
                mode: RegisterMode::Initial {},
            },
            stack.clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    assert!(matches!(
        forged,
        CentralWorkOutcome::Answered(RegisterFleetSessionReply::WrongSecret {})
    ));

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

    // Pause Mac B right before its RegisterFleetSession(CentralGrant) reaches Central.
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
    let mac_b_dir = stack.mac_b.root.path().to_string_lossy().into_owned();
    let create_task = tokio::spawn(async move {
        mac_a_supervisor
            .create_remote_from_authenticated_session(
                ConversationCreateRequest {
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
                },
                parent_creator,
                None,
                Duration::from_secs(15),
            )
            .await
    });

    // Wait until Central minted the grant, dispatched CallMac(CreateSession) to Mac B,
    // and Mac B spawned the ACP session and paused right before RegisterFleetSession.
    arrived
        .await
        .expect("Mac B reached RegisterFleetSession hold");

    // End the Parent session on Mac A while Mac B's grant is in flight!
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
                },
                cause: RouterEndCause::EndedForGood {},
            },
            stack.clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    assert!(matches!(ended, CentralWorkOutcome::Answered(_)));

    // Release Mac B's RegisterFleetSession -> Central MUST fence with SessionEnded!
    let _ = release.send(());
    let outcome = create_task.await.expect("create task joins");
    assert!(
        outcome.is_err(),
        "in-flight remote create grant must be fenced after parent ended: {outcome:?}"
    );

    // Confirm ZERO delegate rows were committed on Central for the ended parent.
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
