//! Two-Mac + real Tokio Central + real Person WS + real Hop 1 MCP + real ACP E2E proof
//! for Goal #2 (Cross-Mac `CreateSession` over Central `CallMac`, #487), and for a live
//! parent's approval tools and notices (`approvals/DEL-15`, V13 and V15).

#[path = "joined_remote_create_stack/admitted_chat_refusal_cases.rs"]
mod admitted_chat_refusal_cases;
#[path = "joined_remote_create_stack/admitted_chat_session_tools_cases.rs"]
mod admitted_chat_session_tools_cases;
#[path = "joined_remote_create_stack/fixture.rs"]
pub(super) mod fixture;
#[path = "joined_remote_create_stack/fixture_admissions.rs"]
mod fixture_admissions;
#[path = "joined_remote_create_stack/fixture_central_rows.rs"]
mod fixture_central_rows;
#[path = "joined_remote_create_stack/full_access_approval_cases.rs"]
mod full_access_approval_cases;
#[path = "joined_remote_create_stack/hardening_cases.rs"]
mod hardening_cases;
#[path = "joined_remote_create_stack/interactive_admission_address_case.rs"]
mod interactive_admission_address_case;
#[path = "joined_remote_create_stack/interactive_admission_cases.rs"]
mod interactive_admission_cases;
#[path = "joined_remote_create_stack/interactive_admission_cli_case.rs"]
mod interactive_admission_cli_case;
#[path = "joined_remote_create_stack/interactive_admission_guard_cases.rs"]
mod interactive_admission_guard_cases;
#[path = "joined_remote_create_stack/interactive_admission_recovery_case.rs"]
mod interactive_admission_recovery_case;
#[path = "joined_remote_create_stack/parent_approval_cases.rs"]
mod parent_approval_cases;
#[path = "joined_remote_create_stack/parent_approval_cli_case.rs"]
mod parent_approval_cli_case;
#[path = "joined_remote_create_stack/parent_approval_deadline_case.rs"]
mod parent_approval_deadline_case;
#[path = "joined_remote_create_stack/parent_approval_matrix_cases.rs"]
mod parent_approval_matrix_cases;
#[path = "joined_remote_create_stack/parent_approval_probes.rs"]
mod parent_approval_probes;
#[path = "joined_remote_create_stack/parent_approval_restore_cases.rs"]
mod parent_approval_restore_cases;
#[path = "joined_remote_create_stack/parent_approval_support.rs"]
mod parent_approval_support;
#[path = "joined_remote_create_stack/parent_approval_v13_proof_cases.rs"]
mod parent_approval_v13_proof_cases;
#[path = "joined_remote_create_stack/parent_notice_cases.rs"]
mod parent_notice_cases;
#[path = "joined_remote_create_stack/parent_notice_codex_tier_cases.rs"]
mod parent_notice_codex_tier_cases;
#[path = "joined_remote_create_stack/parent_notice_drain_cases.rs"]
mod parent_notice_drain_cases;
#[path = "joined_remote_create_stack/parent_notice_drain_retry_cases.rs"]
mod parent_notice_drain_retry_cases;
#[path = "joined_remote_create_stack/parent_notice_link_case.rs"]
mod parent_notice_link_case;
#[path = "joined_remote_create_stack/parent_notice_setting_wait_case.rs"]
mod parent_notice_setting_wait_case;
#[path = "joined_remote_create_stack/parent_notice_shutdown_case.rs"]
mod parent_notice_shutdown_case;
#[path = "joined_remote_create_stack/parent_notice_wake_cases.rs"]
mod parent_notice_wake_cases;
#[path = "joined_remote_create_stack/parent_notice_wake_restart_case.rs"]
mod parent_notice_wake_restart_case;
#[path = "joined_remote_create_stack/parent_notice_wire_cases.rs"]
mod parent_notice_wire_cases;
#[path = "joined_remote_create_stack/vocabulary_close_reopen_case.rs"]
mod vocabulary_close_reopen_case;

use std::time::Duration;

use central_link_protocol::{
    session_create_rpc::{CreateRemoteSessionRefusal, CreateRemoteSessionReply},
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use collaboration_contracts::{
    AuthenticatedSessionCreator, McpAuthenticatedCaller, McpTokenAuthOutcome,
    ProviderConversationBackend, SessionMcpTokenAuthenticator,
};
use collaboration_protocol::{
    ConversationCreateRequest, EndpointRef, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, SessionCreateGrant,
    SessionCreator, SessionKind,
};
use router_clock::RuntimeClock as _;
use serde_json::json;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::{MachineId, WorkspaceId};

use fixture::{TwoMacRemoteCreateStack, captured_token_for, post_mcp_http};

#[tokio::test]
async fn remote_create_preflight_refuses_a_changed_operation_before_provider_dispatch() {
    use central_link_protocol::session_create_rpc::ExecuteCreateSessionReply;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use switchboard_session_registration::{
        ProviderSessionRegistration, RemoteCreateRuntimeTarget, remote_create_executor,
    };

    const ISSUED: &str = "019a0000-0000-7000-8000-000000001136";
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_b;
    let hold = &mac.kinds.create_hold;
    hold.close();
    let request = TwoMacRemoteCreateStack::owner_request(
        ISSUED,
        mac.machine_id.clone(),
        Some(stack.workspace_a.clone()),
        mac.root.path(),
        "acceptEdits",
        false,
    );
    let created = {
        let original = stack.owner_create(request);
        tokio::pin!(original);
        tokio::select! {
            () = hold.until_arrived(1) => {}
            _ = &mut original => panic!("create completed before the target released it"),
        }
        let (target, mut altered) = mac
            .wire
            .until(|log| log.create_request(ISSUED).is_some())
            .await
            .create_request(ISSUED)
            .unwrap();
        altered.operation_id = "019a0000-0000-7000-8000-000000001137".to_owned();

        let registrar = ProviderSessionRegistration::new(
            mac.mac.system.central_calls(),
            mac.custody.clone(),
            mac.store.clone(),
            mac.credentials.clone(),
            mac.clock.clone(),
            None,
        );
        let endpoint = mac.endpoint.clone();
        let invocations = Arc::new(AtomicUsize::new(0));
        let counter = invocations.clone();
        let executor = remote_create_executor(
            Arc::new(move |_| {
                Some(RemoteCreateRuntimeTarget {
                    registrar: registrar.clone(),
                    endpoint: endpoint.clone(),
                })
            }),
            Arc::new(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    Err(CreateRemoteSessionRefusal::execution_failed(
                        "unexpected provider dispatch",
                    ))
                })
            }),
        );
        let refusal = executor.execute_create_session(target, altered).await;
        assert_eq!(invocations.load(Ordering::SeqCst), 0);
        assert_eq!(
            refusal,
            ExecuteCreateSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::CreatorNotAllowed {},
            }
        );

        // Only the still-pending grant on this original call can settle the owner's request.
        hold.release();
        original.await
    };
    assert!(
        matches!(&created, CreateRemoteSessionReply::Created { target, .. }
        if target.machine_id == mac.machine_id),
        "{created:?}"
    );
    stack.close().await;
}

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
        provider_endpoint,
    } = reply
    else {
        panic!("expected Created from Owner Person WS, got {reply:?}");
    };
    assert_eq!(target.machine_id, stack.mac_b.machine_id);
    assert!(target.session_id.as_str().starts_with("remote-claude-"));
    assert_eq!(
        provider_endpoint.service_id,
        String::from(stack.mac_b.endpoint.service_id.clone())
    );
    assert_eq!(
        provider_endpoint.endpoint_id,
        String::from(stack.mac_b.endpoint.endpoint_id.clone())
    );
    assert_ne!(
        provider_endpoint.service_id,
        stack.mac_b.machine_id.as_str()
    );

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
                "serviceId": stack.mac_b.endpoint.service_id,
                "endpointId": "claude-local",
            },
            "targetMachineId": stack.mac_b.machine_id.as_str(),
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
    // A program that Mac B does not run, and the one that no other Mac can start.
    for (operation, endpoint, mode, answer) in [
        (
            "019a0000-0000-7000-8000-000000002007",
            "cursor-local",
            "agent",
            "Cursor is not ready on that Mac",
        ),
        (
            "019a0000-0000-7000-8000-000000002008",
            "codex-local",
            "auto",
            "Codex sessions cannot be started from another Mac",
        ),
    ] {
        let mut call = remote_create_call(operation, mode, None);
        call["params"]["arguments"]["endpoint"]["endpointId"] = json!(endpoint);
        let (_, refused) = post_mcp_http(stack.mac_a.mcp_addr, Some(&parent_bearer), &call).await;
        assert!(refused.contains(answer), "{endpoint}: {refused}");
    }
    let mac_b_service_id = String::from(stack.mac_b.endpoint.service_id.clone());
    assert!(
        body.contains(&mac_b_service_id),
        "expected Mac B authoritative serviceId in created target: {body}"
    );
    assert!(
        !body.contains(stack.mac_b.machine_id.as_str()),
        "returned SessionRef must use Mac B's ServiceId, not MachineId: {body}"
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
            sql: "SELECT s.central_session_id, s.current_machine_id, s.current_agent_session_id, d.parent_session_id \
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

    // Case 2c: B creates a child on A. A cannot create a third level on B.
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
                target_machine_id: Some(stack.mac_a.machine_id.to_string()),
                full_access_approval_id: None,
            },
            delegate_creator,
            None,
            Duration::from_secs(15),
        )
        .await;
    let collaboration_protocol::ConversationCreateOutcome::Created {
        target: nested_ref, ..
    } = nested.expect("depth two created")
    else {
        panic!("expected a created session on A")
    };
    assert_eq!(nested_ref.endpoint, stack.mac_a.endpoint);
    let nested_proof = parent_approval_support::parent_proof(&stack, &nested_ref).await;
    assert_nested_approvals(
        &stack,
        &nested_proof.central_session_id,
        (&parent_ref, &parent_central_id, &parent_bearer),
        delegate_agent_session,
        delegate_central_id,
        &delegate_token,
    )
    .await;
    let nested_creator = AuthenticatedSessionCreator::from_authenticated_caller(
        &McpAuthenticatedCaller::Session(nested_ref.clone()),
    )
    .unwrap();
    let too_deep = stack
        .mac_a
        .supervisor
        .create_remote_from_authenticated_session(
            ConversationCreateRequest {
                operation_id: OperationId::try_from(
                    "019a0000-0000-7000-8000-000000002104".to_owned(),
                )
                .unwrap(),
                endpoint: EndpointRef {
                    service_id: stack.mac_b.endpoint.service_id.clone(),
                    endpoint_id: stack.mac_b.endpoint.endpoint_id.clone(),
                },
                generation: None,
                working_directory: ProviderWorkingDirectory::try_from(
                    stack.mac_b.root.path().to_string_lossy().into_owned(),
                )
                .unwrap(),
                created_by: ProviderIdentity::Session(nested_ref.clone()),
                approver: ProviderIdentity::Session(nested_ref),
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
                target_machine_id: Some(stack.mac_b.machine_id.to_string()),
                full_access_approval_id: None,
            },
            nested_creator,
            None,
            Duration::from_secs(15),
        )
        .await;
    let err = too_deep.expect_err("depth three must be refused");
    assert_eq!(
        err.kind,
        collaboration_protocol::ConversationOperationFailureKind::CreatorNotAllowed
    );

    // Case 2d: Communication permission cannot override a delegate's workspace.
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
        target_machine_id: Some(stack.mac_b.machine_id.to_string()),
        full_access_approval_id: None,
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
    stack.seed_collaboration(&stack.workspace_a, &ws_b).await;
    let still_denied = stack
        .mac_a
        .supervisor
        .create_remote_from_authenticated_session(
            cross_ws_request("019a0000-0000-7000-8000-000000002006"),
            parent_creator,
            Some(ws_b),
            Duration::from_secs(15),
        )
        .await
        .expect_err("collaboration permits messages but never delegate creation");
    for refusal in [denied_cross, still_denied] {
        assert_eq!(
            refusal.kind,
            collaboration_protocol::ConversationOperationFailureKind::CrossWorkspaceDelegateDenied
        );
        assert_eq!(
            refusal.effect,
            collaboration_protocol::ProviderOperationEffect::None
        );
        assert_eq!(
            String::from(refusal.message),
            fleet_identity_protocol::CROSS_WORKSPACE_DELEGATE_MESSAGE
        );
    }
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
                    execution: fleet_identity_protocol::SessionStartExecution::new(
                        "spoof".into(),
                        "auto".into(),
                        fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
                    )
                    .unwrap(),
                    grant: SessionCreateGrant::from_bytes(&[0xEE; 32]),
                },
                mode: RegisterMode::Initial {},
                title: None,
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

async fn assert_nested_approvals(
    stack: &TwoMacRemoteCreateStack,
    requester: &workspace_ids::CentralSessionId,
    (root, root_id, root_bearer): (&SessionRef, &workspace_ids::CentralSessionId, &str),
    parent_session: &str,
    parent_id: &str,
    parent_bearer: &str,
) {
    use parent_approval_probes::destinations;
    use parent_approval_support::{coordination, coordination_at, request_state, text};
    let root_prompts = stack.mac_a.prompt_tap();
    let parent_prompts = stack.mac_b.prompt_tap();
    let first = vec![text("parent_session"), text(parent_id)];
    let second = vec![text("parent_session"), text(root_id.as_str())];
    for (ordinal, direct) in [(0xb1, true), (0xb2, false)] {
        let id = parent_notice_wire_cases::raise_on_mac_a(stack, requester, ordinal).await;
        let prompt = parent_prompts.next().await;
        assert_eq!(prompt.session_id, parent_session);
        assert!(prompt.text.contains(id.as_str()));
        prompt.release().await;
        assert_eq!(destinations(stack, &id).await, vec![first.clone()]);
        if direct {
            let answer = coordination_at(
                stack.mac_b.mcp_addr,
                Some(parent_bearer),
                "approval_decide",
                json!({"requestId": id, "answer":{"kind":"approval","optionId":1}}),
            )
            .await;
            assert_eq!(answer.returned()["kind"], "savedDecision", "{answer:?}");
            let state = request_state(stack, &id).await;
            assert_eq!(
                state.first().and_then(|row| row.first()),
                Some(&text("ended"))
            );
            assert_eq!(destinations(stack, &id).await, vec![first.clone()]);
            assert!(root_prompts.none_waiting().await);
        } else {
            let pass = coordination_at(
                stack.mac_b.mcp_addr,
                Some(parent_bearer),
                "approval_pass_on",
                json!({"requestId":id}),
            )
            .await;
            assert_eq!(pass.returned()["kind"], "passedOn", "{pass:?}");
            let prompt = root_prompts.next().await;
            assert_eq!(prompt.session_id, String::from(root.session_id.clone()));
            assert!(prompt.text.contains(id.as_str()));
            prompt.release().await;
            assert_eq!(
                destinations(stack, &id).await,
                vec![first.clone(), second.clone()]
            );
            let people = coordination(
                stack,
                Some(root_bearer),
                "approval_pass_on",
                json!({"requestId":id}),
            )
            .await;
            assert_eq!(people.returned()["kind"], "passedOn", "{people:?}");
            assert_eq!(
                destinations(stack, &id).await,
                vec![
                    first.clone(),
                    second.clone(),
                    vec![text("people"), text("")]
                ]
            );
        }
    }
}
