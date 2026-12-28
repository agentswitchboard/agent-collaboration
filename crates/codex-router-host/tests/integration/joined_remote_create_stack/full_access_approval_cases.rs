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
use super::parent_approval_deadline_case::live_until;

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
    let saved = mac_a
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.resume.requested_mode.as_deref(), Some(FULL_ACCESS));
    assert!(
        approval_status(&stack, &approval)
            .await
            .consumed_at
            .is_some()
    );

    // Presented again, the used approval changes nothing.
    let replayed = elevate(Some(approval)).await.unwrap_err();
    assert_eq!(
        replayed.kind,
        ProviderSettingsFailureKind::WrongActor,
        "{replayed:?}"
    );
    assert!(replayed.message.contains("Central refused"), "{replayed:?}");

    let clock = stack.clock.clone();
    let root = stack.close_preserving_mac_a_root().await;
    restore_approved_mode(root.path(), &target, clock).await;
}

/// Oracle: Central's one 15-minute window for a full-access approval
/// (`SESSION_APPROVAL_LIFETIME_SECONDS`), as `consume_full_access` enforces
/// it; Verifier and Reviewer on e8ff10184 named this refusal unproven. An
/// approved start presented after its window is refused by real Central as
/// expired, nothing starts, and the approval is never spent. The wrong build
/// lets an approved id start a session at any later time.
#[tokio::test]
async fn an_expired_full_access_approval_starts_nothing() {
    // Arrange: the owner approves exactly this start, then its window passes.
    let stack = TwoMacRemoteCreateStack::start().await;
    const EXPIRED: &str = "019a0000-0000-7000-8000-0000000046a1";
    let raised_at = stack.clock.utc_now();
    let approval = approved_full_access(
        &stack,
        create_target(EXPIRED),
        "019a0000-0000-7000-8000-0000000046b1",
    )
    .await;
    let window = chrono::Duration::seconds(
        central_link_protocol::session_action_approval_rpc::SESSION_APPROVAL_LIFETIME_SECONDS,
    );
    // Both Macs live through the window on the one clock, keeping their links
    // and renewing their bearers, so the refusal can only be Central's.
    live_until(
        &stack,
        None,
        raised_at + window + chrono::Duration::seconds(1),
    )
    .await;

    // Act
    let refused = start_full_access(&stack, EXPIRED, Some(approval.clone())).await;

    // Assert
    let failure = refused.unwrap_err();
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::AuthenticationRequired,
        "{failure:?}"
    );
    assert!(
        format!("{failure:?}").contains("ApprovalExpired"),
        "refused as expired by Central: {failure:?}"
    );
    assert!(
        approval_status(&stack, &approval)
            .await
            .consumed_at
            .is_none(),
        "an expired approval is never spent"
    );
    stack.close().await;
}

/// Oracle: D119 P1, an elevation approval covers exactly one session
/// (`consume_full_access` refuses `ApprovalTargetMismatch`); Verifier and
/// Reviewer on e8ff10184 named this refusal unproven. An approval the owner
/// gave for session A, presented to move session B into full access, is
/// refused by real Central, leaves B unchanged, and stays usable for A. The
/// wrong build lets one approval elevate any session of the workspace.
#[tokio::test]
async fn an_elevation_approval_for_one_session_does_not_move_another() {
    // Arrange: two running sessions on Mac A; the owner approves moving A.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let (approved_target, approved_central_id, _) = mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-0000000047a1",
            stack.workspace_a.clone(),
            mac_a.root.path(),
        )
        .await;
    let (other_target, _, _) = mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-0000000047a2",
            stack.workspace_a.clone(),
            mac_a.root.path(),
        )
        .await;
    let approval = approved_full_access(
        &stack,
        SessionFullAccessTarget::ElevateSession {
            central_session_id: approved_central_id,
            agent_session_id: String::from(approved_target.session_id.clone())
                .parse()
                .unwrap(),
            mode: FULL_ACCESS.to_owned().try_into().unwrap(),
        },
        "019a0000-0000-7000-8000-0000000047b1",
    )
    .await;
    let elevate = |target: &SessionRef| {
        mac_a.supervisor.settings_set_with_transport(
            ProviderSettingsSetRequest {
                target: target.clone(),
                actor: bootstrap_caller(mac_a),
                setting: ProviderSettingName::Mode,
                full_access_approval_id: Some(approval.clone()),
                value: FULL_ACCESS.to_owned(),
            },
            SettingsTransportAuthority::ModelTcp,
        )
    };

    // Act
    let mismatched = elevate(&other_target).await;

    // Assert: Central refuses the other session, which is not moved.
    let refused = mismatched.unwrap_err();
    assert_eq!(
        refused.kind,
        ProviderSettingsFailureKind::WrongActor,
        "{refused:?}"
    );
    assert!(
        refused.message.contains("ApprovalTargetMismatch"),
        "refused as a target mismatch by Central: {refused:?}"
    );
    assert!(
        approval_status(&stack, &approval)
            .await
            .consumed_at
            .is_none(),
        "the mismatched attempt spends nothing"
    );
    // The approval still moves exactly the session it names.
    let moved = elevate(&approved_target).await.unwrap();
    assert_eq!(moved.effective_settings.mode.as_deref(), Some(FULL_ACCESS));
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

/// One `host.sock` exchange against Mac A: the request goes through the lifecycle owner's
/// real accept and dispatch path with Mac A's own admission service; answers stdout of
/// the compiled CLI run, or the terminal frame of a raw `request`.
async fn over_mac_a_host_sock<Output>(
    stack: &TwoMacRemoteCreateStack,
    operator_root: &std::path::Path,
    client: impl Future<Output = Output>,
) -> Output {
    let paths = codex_router_host::HostCoordinationPaths::for_router_root(operator_root);
    let instance = codex_router_host::HostInstance::acquire(paths).unwrap();
    let (output, ()) = tokio::join!(
        client,
        codex_router_host::serve_one_operator_exchange(
            &instance,
            operator_root,
            Some(stack.mac_a.interactive.clone()),
        )
    );
    output
}

/// The compiled `codex-router session request-full-access` raises the owner's approval
/// through Mac A's real `host.sock` dispatcher; the owner approves it at Central; the served
/// MCP `conversation_create` naming exactly that id starts the full-access session once;
/// `host.sock` then reads it `used`, and the same id presented again starts nothing.
#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p codex-router-cli --bin codex-router`, sign it with scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-router, then set CODEX_ROUTER_BINARY=target/debug/codex-router and run with --run-ignored only"]
async fn a_compiled_request_full_access_approval_is_consumed_once_by_the_served_mcp_create() {
    use codex_router_host::{OperatorFrame, OperatorRequest, SessionApprovalStanding};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    // Arrange: the CLI build under test; a running session on Mac A with its own Hop 1
    // bearer; a short private root for Mac A's operator socket.
    let binary = std::env::var_os("CODEX_ROUTER_BINARY")
        .unwrap_or_else(|| panic!("CODEX_ROUTER_BINARY must name the built codex-router"));
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let (parent, _, bearer) = mac_a
        .start_operator_session(
            "019a0000-0000-7000-8000-0000000045a1",
            stack.workspace_a.clone(),
            mac_a.root.path(),
        )
        .await;
    let operator_root = collaboration_central_tokio::test_support::socket_root().unwrap();
    // The compiled CLI reads the Sign-in origin alongside its own short operator socket.
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(operator_root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let machine = switchboard_credentials_store::load_or_create_machine_id_with_clock(
        operator_root.path(),
        stack.clock.as_ref(),
        stack.clock.utc_now().timestamp_millis(),
    )
    .await
    .unwrap();
    let enrollment = switchboard_machine_enrollment_store::test_support::open_fixture_store(
        operator_root.path(),
        machine.clone(),
        stack.clock.clone(),
    )
    .await;
    switchboard_machine_enrollment_store::test_support::write_fixture_enrollment_for_owner(
        &enrollment,
        machine,
        stack.central.organization_id.as_str().parse().unwrap(),
        "019a0000-0000-7000-8000-0000000045a4".parse().unwrap(),
        None,
    )
    .await;
    enrollment.close().await.unwrap();
    const APPROVED: &str = "019a0000-0000-7000-8000-0000000045a2";
    const REPLAYED: &str = "019a0000-0000-7000-8000-0000000045a3";

    // Act: the compiled CLI asks Mac A's owner to allow exactly this start.
    let mut command = tokio::process::Command::new(&binary);
    command
        .args(["session", "request-full-access", "--create", APPROVED])
        .args(["--workspace", stack.workspace_a.as_str()])
        .arg("--router-root")
        .arg(operator_root.path())
        .env_remove("CODEX_ROUTER_ROOT");
    let output = over_mac_a_host_sock(&stack, operator_root.path(), command.output())
        .await
        .unwrap();
    let printed = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{printed}");
    let approval_id = printed
        .lines()
        .find_map(|line| line.trim().strip_prefix("approval id:"))
        .map(str::trim)
        .unwrap_or_else(|| panic!("no approval id printed: {printed}"))
        .to_owned();
    assert!(
        printed.contains(&format!("https://sign-in.example/approvals/{approval_id}")),
        "{printed}"
    );
    stack
        .central
        .approve_session_as_owner(&approval_id)
        .await
        .unwrap();

    // Act: the served MCP create names exactly that compiled-CLI-raised approval.
    let approval: SessionApprovalId = approval_id.parse().unwrap();
    let create = mcp_full_access_create(mac_a, &parent, APPROVED, Some(&approval));
    let (status, body) =
        super::fixture::post_mcp_http(mac_a.mcp_addr, Some(&bearer), &create).await;

    // Assert: the full-access session starts once.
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
    assert!(
        matches!(
            waited.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Created { .. },
            }
        ),
        "expected the approved full-access session: {:?}",
        waited.output
    );
    assert!(
        approval_status(&stack, &approval)
            .await
            .consumed_at
            .is_some()
    );

    // Assert: Mac A's `host.sock` now reads the approval spent.
    let check = OperatorRequest::CheckSessionApproval {
        approval_id: approval_id.clone(),
    };
    let socket = codex_router_host::HostCoordinationPaths::for_router_root(operator_root.path())
        .operator_socket()
        .to_owned();
    let raw = over_mac_a_host_sock(&stack, operator_root.path(), async {
        let mut stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
        stream
            .write_all(&codex_router_host::encode_operator_request(&check).unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        raw
    })
    .await;
    let frames = raw
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| codex_router_host::decode_operator_frame(line).unwrap())
        .collect::<Vec<_>>();
    let [OperatorFrame::Terminal(terminal)] = frames.as_slice() else {
        panic!("expected exactly one terminal frame: {frames:?}");
    };
    assert_eq!(
        terminal.session_approval().map(|read| read.standing),
        Some(SessionApprovalStanding::Used),
        "{}",
        terminal.message()
    );

    // Assert: presented again for another create, the spent approval starts nothing.
    let replay = mcp_full_access_create(mac_a, &parent, REPLAYED, Some(&approval));
    let (status, body) =
        super::fixture::post_mcp_http(mac_a.mcp_addr, Some(&bearer), &replay).await;
    assert_eq!(status, 200, "replayed: {body}");
    assert!(body.contains("\"isError\":true"), "replayed: {body}");
    assert!(body.contains("authenticationRequired"), "replayed: {body}");
    stack.close().await;
}

/// Start a new Host provider runtime with only the original SQLite file.
/// The fresh peer starts in Plan and requires the exact mode and session.
/// Central is offline and there is no approval id on a load.
async fn restore_approved_mode(
    root: &std::path::Path,
    target: &SessionRef,
    clock: std::sync::Arc<router_clock::ManualClock>,
) {
    use codex_router_host::provider_test_support::{AcpFixtureScript, bind_scripted_provider};
    use serde_json::json;
    use std::sync::Arc;
    use switchboard_session_store::ProviderOperationStore;

    let mut store = ProviderOperationStore::open(&root.join("provider.sqlite"))
        .await
        .unwrap();
    let saved = store.session_record(target).await.unwrap().unwrap();
    assert_eq!(saved.resume.requested_mode.as_deref(), Some(FULL_ACCESS));
    let store = Arc::new(tokio::sync::Mutex::new(store));
    let session = String::from(target.session_id.clone());
    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion":1}))
        .respond("init", json!({
            "protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}
        }))
        .expect_request("load","session/load",json!({"sessionId":session}))
        .respond("load",json!({"modes":{
            "currentModeId":"plan",
            "availableModes":[{"id":"plan","name":"Plan"},{"id":FULL_ACCESS,"name":"Full access"}]
        }}))
        .expect_request("restore","session/set_mode",json!({"sessionId":session,"modeId":FULL_ACCESS}))
        .respond("restore",json!({}));
    let binding = super::fixture::claude_binding(
        &String::from(target.endpoint.service_id.clone()),
        "019c0000-0000-7000-8000-00000000e003",
    );
    let (supervisor, _hub) = bind_scripted_provider(
        binding,
        script.launch(),
        store,
        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock,
    )
    .await
    .unwrap();
    let operation_id = OperationId::generate();
    supervisor
        .load(collaboration_protocol::ConversationLoadRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            working_directory: saved.working_directory,
            requested_policy: saved.requested_policy,
            requested_by: saved.created_by,
            approver: saved.approver,
        })
        .await
        .unwrap();
    let loaded = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap();
    let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::Loaded {
                target: restored,
                effective_settings,
            },
    } = &loaded.output
    else {
        panic!("expected a restored session, got {:?}", loaded.output);
    };
    assert_eq!(restored, target);
    assert_eq!(effective_settings.mode.as_deref(), Some(FULL_ACCESS));
    supervisor.shutdown().await.unwrap();
}
