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
#[path = "joined_remote_create_stack/ordinary_session_cases.rs"]
mod ordinary_session_cases;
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
use router_clock::ClockNow as _;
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

#[path = "remote_delegate_cases.rs"]
mod remote_delegate_cases;

#[tokio::test]
async fn person_codex_create_without_native_binding_invokes_only_the_adapter() {
    use central_link_protocol::session_create_rpc::ExecuteCreateSessionReply;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    const ISSUED: &str = "019a0000-0000-7000-8000-000000001138";
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_b;
    assert!(
        mac.supervisor
            .endpoint_for_provider(collaboration_protocol::ProviderKind::Codex)
            .is_none()
    );
    let mut request = TwoMacRemoteCreateStack::owner_request(
        ISSUED,
        mac.machine_id.clone(),
        Some(stack.workspace_a.clone()),
        mac.root.path(),
        "auto",
        false,
    );
    request.agent_program = HarnessKind::Codex;
    request.model = Some("gpt-5.6-sol".to_owned());
    request.effort = Some("medium".to_owned());

    // Hold the original call while exercising the same grant with the adapter installed.
    let hold = &mac.kinds.create_hold;
    hold.close();
    {
        let original = stack.owner_create(request);
        tokio::pin!(original);
        tokio::select! {
            () = hold.until_arrived(1) => {}
            reply = &mut original => panic!("no Codex call reached the target: {reply:?}"),
        }
        let (target, create) = mac
            .wire
            .until(|log| log.create_request(ISSUED).is_some())
            .await
            .create_request(ISSUED)
            .unwrap();
        let endpoint = EndpointRef {
            service_id: mac.endpoint.service_id.clone(),
            endpoint_id: "codex-local".to_owned().try_into().unwrap(),
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let executor = mac.supervisor.remote_create_with_adapter_for_test(
            endpoint.clone(),
            Arc::new(move |admitted| {
                assert!(admitted.is_person_create());
                assert_eq!(admitted.request().endpoint, endpoint);
                count.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    Err(CreateRemoteSessionRefusal::execution_failed(
                        "adapter reached",
                    ))
                })
            }),
        );
        assert_eq!(
            executor.execute_create_session(target, create).await,
            ExecuteCreateSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::execution_failed("adapter reached")
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        hold.release();
        assert!(matches!(
            original.await,
            CreateRemoteSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::UnsupportedProgram {}
            }
        ));
    }
    stack.close().await;
}
