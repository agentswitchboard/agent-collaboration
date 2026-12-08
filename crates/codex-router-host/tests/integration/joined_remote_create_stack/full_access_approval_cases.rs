//! Approval-gated full access (`initiative/D119`, P1) on Mac A against the real Tokio
//! Central: a `bypassPermissions` start and a running session's move into
//! `bypassPermissions` are refused without the Mac owner's approval, go ahead once with an
//! approved `session_full_access` for exactly that target, and are refused when the same
//! approval is presented again. The approval is raised over Mac A's own machine link.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail immediately on broken fixture preconditions."
)]

use std::time::Duration;

use central_link_protocol::person_link_rpc::SessionFullAccessTarget;
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalReply, SessionActionApprovalRpc,
};
use collaboration_contracts::{ProviderConversationBackend as _, SettingsTransportAuthority};
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderSettingName, ProviderSettingsFailureKind,
    ProviderSettingsSetRequest, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
};
use router_clock::RuntimeClock as _;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use workspace_ids::SessionApprovalId;

use super::fixture::{MacNode, TwoMacRemoteCreateStack};

const FULL_ACCESS: &str = "bypassPermissions";

/// Raises a `session_full_access` approval for `target` over Mac A's link, approves it as
/// the Mac owner at Central, and answers its id.
async fn approved_full_access(
    stack: &TwoMacRemoteCreateStack,
    target: SessionFullAccessTarget,
    operation: &str,
) -> SessionApprovalId {
    let raised = stack
        .mac_a
        .mac
        .system
        .central_calls()
        .call::<SessionActionApprovalRpc>(
            stack.central.organization_id.clone(),
            SessionActionApprovalOp::RequestSessionFullAccess {
                operation_id: operation.parse().unwrap(),
                workspace_id: stack.workspace_a.clone(),
                target,
                requested_by_session_id: None,
                note: None,
            },
            stack.clock.monotonic_now().after(Duration::from_secs(30)),
        )
        .await;
    let approval = match raised {
        CentralWorkOutcome::Answered(SessionActionApprovalReply::Pending { approval }) => approval,
        CentralWorkOutcome::Answered(other) => panic!("Central answered {other:?}"),
        _ => panic!("the full-access approval did not reach Central"),
    };
    stack
        .central
        .approve_session_as_owner(approval.approval_id.as_str())
        .await
        .unwrap();
    approval.approval_id
}

fn bootstrap_caller(mac: &MacNode) -> ProviderIdentity {
    ProviderIdentity::Session(SessionRef {
        endpoint: mac.endpoint.clone(),
        session_id: SessionId::try_from("owner-bootstrap".to_owned()).unwrap(),
    })
}

/// Starts a `bypassPermissions` session on Mac A as the operator, with `approval`.
async fn start_full_access(
    stack: &TwoMacRemoteCreateStack,
    operation: &str,
    approval: Option<SessionApprovalId>,
) -> Result<SessionRef, Box<ConversationOperationFailure>> {
    let mac = &stack.mac_a;
    let request = ConversationCreateRequest {
        operation_id: OperationId::try_from(operation.to_owned()).unwrap(),
        endpoint: mac.endpoint.clone(),
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(
            mac.root.path().to_string_lossy().into_owned(),
        )
        .unwrap(),
        created_by: bootstrap_caller(mac),
        approver: bootstrap_caller(mac),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some(FULL_ACCESS.to_owned()),
            ..ProviderRequestedSettings::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: approval,
    };
    let admitted = mac
        .supervisor
        .admit_fixture_start_for_test(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(stack.workspace_a.clone()),
            },
        )
        .unwrap_or_else(|error| panic!("admit operator start: {}", error.message()));
    mac.supervisor
        .create_admitted_for_test(admitted)
        .await
        .map_err(Box::new)?;
    let waited = mac
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: OperationId::try_from(operation.to_owned()).unwrap(),
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap();
    match waited.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => Ok(target),
        other => panic!("expected a Created full-access session, got {other:?}"),
    }
}

fn create_target(operation: &str) -> SessionFullAccessTarget {
    SessionFullAccessTarget::CreateSession {
        endpoint_id: "claude-local".to_owned().try_into().unwrap(),
        operation_id: operation.to_owned().try_into().unwrap(),
        mode: FULL_ACCESS.to_owned().try_into().unwrap(),
    }
}

fn refused_for_authentication(refused: Result<SessionRef, Box<ConversationOperationFailure>>) {
    let failure = refused.unwrap_err();
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::AuthenticationRequired,
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_full_access_start_needs_its_owner_approval_and_uses_it_once() {
    let stack = TwoMacRemoteCreateStack::start().await;
    const UNAPPROVED: &str = "019a0000-0000-7000-8000-0000000041a1";
    const APPROVED: &str = "019a0000-0000-7000-8000-0000000041a2";
    const REPLAYED: &str = "019a0000-0000-7000-8000-0000000041a3";

    // Without an approval nothing starts.
    refused_for_authentication(start_full_access(&stack, UNAPPROVED, None).await);

    // An approval for another operation does not fit this one.
    let other = approved_full_access(
        &stack,
        create_target(REPLAYED),
        "019a0000-0000-7000-8000-0000000041b0",
    )
    .await;
    refused_for_authentication(start_full_access(&stack, APPROVED, Some(other)).await);

    // The owner's approval for exactly this start lets it run once.
    let approval = approved_full_access(
        &stack,
        create_target(APPROVED),
        "019a0000-0000-7000-8000-0000000041b1",
    )
    .await;
    let started = start_full_access(&stack, APPROVED, Some(approval.clone()))
        .await
        .unwrap();
    assert_eq!(started.endpoint, stack.mac_a.endpoint);

    // Presented again, the used approval starts nothing.
    refused_for_authentication(start_full_access(&stack, REPLAYED, Some(approval)).await);
    stack.close().await;
}

#[tokio::test]
async fn a_running_session_moves_into_full_access_once_with_its_owner_approval() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let (target, central_session_id, _) = mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-0000000042a1",
            stack.workspace_a.clone(),
            mac_a.root.path(),
        )
        .await;
    let elevate = |approval: Option<SessionApprovalId>| {
        mac_a.supervisor.settings_set_with_transport(
            ProviderSettingsSetRequest {
                target: target.clone(),
                actor: bootstrap_caller(mac_a),
                setting: ProviderSettingName::Mode,
                full_access_approval_id: approval,
                value: FULL_ACCESS.to_owned(),
            },
            SettingsTransportAuthority::ModelTcp,
        )
    };

    // The creator may not move it into full access on its own.
    let refused = elevate(None).await.unwrap_err();
    assert_eq!(
        refused.kind,
        ProviderSettingsFailureKind::WrongActor,
        "{refused:?}"
    );

    // With the owner's approval for exactly this session it moves once.
    let approval = approved_full_access(
        &stack,
        SessionFullAccessTarget::ElevateSession {
            central_session_id,
            agent_session_id: String::from(target.session_id.clone()).parse().unwrap(),
            mode: FULL_ACCESS.to_owned().try_into().unwrap(),
        },
        "019a0000-0000-7000-8000-0000000042b1",
    )
    .await;
    let moved = elevate(Some(approval.clone())).await.unwrap();
    assert_eq!(moved.effective_settings.mode.as_deref(), Some(FULL_ACCESS));

    // Presented again, the used approval changes nothing.
    let replayed = elevate(Some(approval)).await.unwrap_err();
    assert_eq!(
        replayed.kind,
        ProviderSettingsFailureKind::WrongActor,
        "{replayed:?}"
    );
    assert!(replayed.message.contains("Central refused"), "{replayed:?}");
    stack.close().await;
}

/// One `conversation_create` tool call naming Mac A's Claude endpoint in
/// `bypassPermissions`, created by `parent`, as a model sends it over `/mcp/session`.
fn mcp_full_access_create(
    mac: &MacNode,
    parent: &SessionRef,
    operation: &str,
    approval: Option<&SessionApprovalId>,
) -> serde_json::Value {
    let mut arguments = serde_json::json!({
        "operationId": operation,
        "endpoint": {"serviceId": mac.endpoint.service_id, "endpointId": "claude-local"},
        "workingDirectory": mac.root.path().to_string_lossy(),
        "access": "workspace-write",
        "mode": FULL_ACCESS,
        "createdBy": {"endpoint": parent.endpoint, "sessionId": parent.session_id},
        "timeoutSeconds": 15,
    });
    if let (Some(approval), Some(fields)) = (approval, arguments.as_object_mut()) {
        fields.insert(
            "fullAccessApprovalId".to_owned(),
            serde_json::json!(approval),
        );
    }
    serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "conversation_create", "arguments": arguments},
    })
}

/// The approval as Central holds it now, read over Mac A's link.
async fn approval_status(
    stack: &TwoMacRemoteCreateStack,
    approval: &SessionApprovalId,
) -> central_link_protocol::person_link_rpc::SessionActionApprovalRecord {
    let read = stack
        .mac_a
        .mac
        .system
        .central_calls()
        .call::<SessionActionApprovalRpc>(
            stack.central.organization_id.clone(),
            SessionActionApprovalOp::CheckSessionActionApproval {
                approval_id: approval.clone(),
            },
            stack.clock.monotonic_now().after(Duration::from_secs(30)),
        )
        .await;
    match read {
        CentralWorkOutcome::Answered(SessionActionApprovalReply::Status { approval }) => *approval,
        CentralWorkOutcome::Answered(other) => panic!("Central answered {other:?}"),
        _ => panic!("the approval read did not reach Central"),
    }
}

/// Raises the owner's approval for Mac A's Claude start `operation` through the
/// Host's own request entry (the service `codex-router session
/// request-full-access` reaches over `host.sock`), approves it as the Mac
/// owner at Central, and answers its id once the Mac reads it approved.
async fn requested_full_access(
    stack: &TwoMacRemoteCreateStack,
    operation: &str,
) -> SessionApprovalId {
    use switchboard_session_registration::{
        FullAccessApprovalInput, FullAccessTargetInput, SessionApprovalStanding,
    };
    let raised = stack
        .mac_a
        .interactive
        .request_full_access(&FullAccessApprovalInput {
            workspace_id: stack.workspace_a.as_str().to_owned(),
            target: FullAccessTargetInput::Create {
                endpoint_id: "claude-local".to_owned(),
                operation_id: operation.to_owned(),
                mode: FULL_ACCESS.to_owned(),
            },
            note: None,
        })
        .await
        .unwrap();
    assert_eq!(raised.standing, SessionApprovalStanding::Pending);
    stack
        .central
        .approve_session_as_owner(&raised.approval_id)
        .await
        .unwrap();
    let read = stack
        .mac_a
        .interactive
        .check_session_approval(&raised.approval_id)
        .await
        .unwrap();
    assert_eq!(read.standing, SessionApprovalStanding::Approved);
    raised.approval_id.parse().unwrap()
}

/// The real served entry point: a session's `conversation_create` over HTTP
/// `/mcp/session`, with its own bearer token, reaches the Host, which uses the
/// owner's `session_full_access` approval once at Central and launches the
/// `bypassPermissions` session; without the approval, or presented again, nothing starts.
/// The approval itself is raised through the Host's production request entry.
#[tokio::test]
async fn a_served_mcp_create_with_its_owner_approval_starts_full_access_once() {
    // Arrange: a running session on Mac A with its own Hop 1 bearer token.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let (parent, _, bearer) = mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-0000000043a1",
            stack.workspace_a.clone(),
            mac_a.root.path(),
        )
        .await;
    const UNAPPROVED: &str = "019a0000-0000-7000-8000-0000000043a2";
    const APPROVED: &str = "019a0000-0000-7000-8000-0000000043a3";
    const REPLAYED: &str = "019a0000-0000-7000-8000-0000000043a4";
    let call = async |operation: &str, approval: Option<&SessionApprovalId>| {
        let create = mcp_full_access_create(mac_a, &parent, operation, approval);
        super::fixture::post_mcp_http(mac_a.mcp_addr, Some(&bearer), &create).await
    };
    let refused = |(status, body): (u16, String), case: &str| {
        assert_eq!(status, 200, "{case}: {body}");
        assert!(body.contains("\"isError\":true"), "{case}: {body}");
        assert!(body.contains("authenticationRequired"), "{case}: {body}");
    };

    // Act and assert: without the owner's approval nothing starts.
    refused(call(UNAPPROVED, None).await, "unapproved");

    // With the owner's approval for exactly this create, raised through the
    // Host's own request entry, it starts once.
    let approval = requested_full_access(&stack, APPROVED).await;
    let (status, body) = call(APPROVED, Some(&approval)).await;
    assert_eq!(status, 200, "approved: {body}");
    assert!(!body.contains("\"isError\":true"), "approved: {body}");
    let waited = mac_a
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: OperationId::try_from(APPROVED.to_owned()).unwrap(),
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap();
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = waited.output
    else {
        panic!(
            "expected the approved full-access session: {:?}",
            waited.output
        );
    };
    assert_eq!(target.endpoint, mac_a.endpoint);
    let used = approval_status(&stack, &approval).await;
    assert!(used.consumed_at.is_some(), "{used:?}");
    // The Mac's own status read reports it spent.
    assert_eq!(
        mac_a
            .interactive
            .check_session_approval(approval.as_str())
            .await
            .unwrap()
            .standing,
        switchboard_session_registration::SessionApprovalStanding::Used
    );

    // Presented again for another create, the used approval starts nothing.
    refused(call(REPLAYED, Some(&approval)).await, "replayed");
    for refused_operation in [UNAPPROVED, REPLAYED] {
        let waited = mac_a
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: OperationId::try_from(refused_operation.to_owned()).unwrap(),
                timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(1).unwrap(),
            })
            .await;
        assert!(
            !matches!(
                waited.as_ref().map(|waited| &waited.output),
                Ok(ConversationOperationWaitOutput::Available {
                    settlement: ConversationOperationSettlement::Created { .. },
                })
            ),
            "{refused_operation} started a session: {waited:?}"
        );
    }
    stack.close().await;
}
