use super::*;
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
        super::super::fixture::post_mcp_http(mac_a.mcp_addr, Some(&bearer), &create).await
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
        super::super::fixture::post_mcp_http(mac_a.mcp_addr, Some(&bearer), &create).await;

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
        super::super::fixture::post_mcp_http(mac_a.mcp_addr, Some(&bearer), &replay).await;
    assert_eq!(status, 200, "replayed: {body}");
    assert!(body.contains("\"isError\":true"), "replayed: {body}");
    assert!(body.contains("authenticationRequired"), "replayed: {body}");
    stack.close().await;
}
