//! The compiled `codex-router session admit` against the Host's real `host.sock`, served by
//! the lifecycle owner's own accept, connection and dispatch path, in the shipping
//! collaboration runtime enrolled with a real Tokio Central (`initiative/D119`, P1).
//!
//! The first admit only raises the Mac owner's approval: the CLI prints it, and no
//! credential row or token file is written. Once the owner approves at Central, the admit
//! that carries `--approval-id` registers the chat and writes its private `0600` token.
//!
//! Ignored by default: it runs the CLI binary the caller built and signed, named by
//! `CODEX_ROUTER_BINARY`, so it never exercises a stale or missing build.

use std::os::unix::fs::PermissionsExt as _;
use std::{path::Path, sync::Arc};

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use router_clock::ManualClock;
use switchboard_central_link::DialAddress;
use switchboard_session_registration::{AdmittedSessionSummary, PendingSessionAdmissionSummary};

use super::interactive_admission_startup::{CURSOR_CHAT, enroll, start_runtime, token_files};
use crate::{HostCoordinationPaths, HostInstance};

const BINARY_VARIABLE: &str = "CODEX_ROUTER_BINARY";

/// Runs the compiled `codex-router session admit --json` for the Cursor chat while the
/// Host's lifecycle owner answers the one operator exchange it makes on `host.sock`.
async fn compiled_admit(
    binary: &std::ffi::OsStr,
    root: &Path,
    runtime: &super::super::CollaborationRuntime,
    approval_id: Option<&str>,
) -> String {
    let instance = HostInstance::acquire(HostCoordinationPaths::for_router_root(root)).unwrap();
    let mut command = tokio::process::Command::new(binary);
    command
        .args(["session", "admit", "--workspace", SESSION_WORKSPACE])
        .args(["--session", CURSOR_CHAT, "--harness", "cursor", "--json"])
        .arg("--router-root")
        .arg(root)
        .env_remove("CODEX_ROUTER_ROOT");
    if let Some(approval_id) = approval_id {
        command.args(["--approval-id", approval_id]);
    }
    let (output, ()) = tokio::join!(command.output(), async {
        for _ in 0..2 {
            crate::lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange(
                &instance,
                root,
                runtime.interactive_session_admission(),
            )
            .await;
        }
    });
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Runs the compiled `codex-router session <arguments>` while the Host's lifecycle owner
/// answers the one operator exchange it makes on `host.sock`, and answers its stdout.
async fn compiled_session_command(
    binary: &std::ffi::OsStr,
    root: &Path,
    runtime: &super::super::CollaborationRuntime,
    arguments: &[&str],
) -> String {
    let instance = HostInstance::acquire(HostCoordinationPaths::for_router_root(root)).unwrap();
    let mut command = tokio::process::Command::new(binary);
    command
        .arg("session")
        .args(arguments)
        .arg("--router-root")
        .arg(root)
        .env_remove("CODEX_ROUTER_ROOT");
    let (output, ()) = tokio::join!(
        command.output(),
        crate::lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange(
            &instance,
            root,
            runtime.interactive_session_admission(),
        )
    );
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Sends `request` over the real `host.sock` while the lifecycle owner's own accept,
/// connection and dispatch path answers it, and answers its one terminal frame.
async fn operator_exchange(
    root: &Path,
    runtime: &super::super::CollaborationRuntime,
    request: crate::OperatorRequest,
) -> crate::HostTerminalResponse {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let paths = HostCoordinationPaths::for_router_root(root);
    let instance = HostInstance::acquire(paths.clone()).unwrap();
    let operator = async {
        let mut stream = tokio::net::UnixStream::connect(paths.operator_socket())
            .await
            .unwrap();
        stream
            .write_all(&crate::encode_operator_request(&request).unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        raw.split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| crate::decode_operator_frame(line).unwrap())
            .collect::<Vec<_>>()
    };
    let (frames, ()) = tokio::join!(
        operator,
        crate::lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange(
            &instance,
            root,
            runtime.interactive_session_admission(),
        )
    );
    let [crate::OperatorFrame::Terminal(terminal)] = frames.as_slice() else {
        panic!("expected exactly one terminal frame: {frames:?}");
    };
    terminal.clone()
}

/// Whether `credentials.sqlite` under the Router root holds any credential for the chat.
async fn holds_credential(root: &Path) -> bool {
    switchboard_credentials_store::CredentialsStore::open_in_directory(root)
        .await
        .unwrap()
        .lookup_session_credential_by_agent_session_id(&CURSOR_CHAT.parse().unwrap())
        .await
        .unwrap()
        .is_some()
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p codex-router-cli --bin codex-router`, sign it with scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-router, then set CODEX_ROUTER_BINARY=target/debug/codex-router and run with --run-ignored only"]
async fn the_compiled_admit_raises_the_owner_approval_then_admits_with_it() {
    // Arrange: the CLI build under test, and a Host runtime enrolled with Central.
    let binary = std::env::var_os(BINARY_VARIABLE)
        .unwrap_or_else(|| panic!("{BINARY_VARIABLE} must name the built codex-router"));
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    central.seat_owner_for_session_approvals().await.unwrap();
    let parent = collaboration_central_tokio::test_support::socket_root().unwrap();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;

    // Act: a first admit, without the owner's approval.
    let printed = compiled_admit(&binary, &root, &runtime, None).await;
    let mut wire: serde_json::Value = serde_json::from_str(&printed).unwrap();
    let fields = wire.as_object_mut().unwrap();
    assert_eq!(fields.remove("workspaceSource").unwrap(), "explicit");
    let url = fields.remove("approvalUrl").unwrap();
    let pending: PendingSessionAdmissionSummary = serde_json::from_value(wire).unwrap();
    assert_eq!(
        url,
        format!("https://sign-in.example/approvals/{}", pending.approval_id)
    );

    // Assert: it only raised the approval; nothing can prove the chat.
    assert_eq!(
        (pending.session_id.as_str(), pending.harness.as_str()),
        (CURSOR_CHAT, "cursor")
    );
    assert_eq!(token_files(&root), 0, "a pending chat gets no token file");
    assert!(
        !holds_credential(&root).await,
        "a pending chat gets no credential"
    );

    // Act: the owner approves at Central; the admit carries the approval id.
    central
        .approve_session_as_owner(&pending.approval_id)
        .await
        .unwrap();
    // The approved push claims immediately. Confirm the same card through the CLI
    // after the Host has published the credential, with the manual clock still held.
    super::interactive_admission_startup::wait_for_admission_token(&root, CURSOR_CHAT).await;
    assert!(holds_credential(&root).await);
    let printed = compiled_admit(&binary, &root, &runtime, Some(&pending.approval_id)).await;
    let mut wire: serde_json::Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(
        wire.as_object_mut()
            .unwrap()
            .remove("workspaceSource")
            .unwrap(),
        "approval"
    );
    let admitted: AdmittedSessionSummary = serde_json::from_value(wire).unwrap();

    // Assert: registered once, with a credential and a private token file.
    assert!(admitted.already_admitted);
    assert_eq!(admitted.session_id, CURSOR_CHAT);
    assert!(holds_credential(&root).await);
    assert_eq!(token_files(&root), 1);
    assert_eq!(
        std::fs::metadata(&admitted.token_file_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}

/// D119 P1, D122: the compiled `codex-router session request-full-access` raises the Mac
/// owner's `session_full_access` approval through the lifecycle owner's real `host.sock`
/// dispatcher and prints its id and clickable Switchboard link; once the owner approves it
/// at Central, the same dispatcher reads it back approved and still unused, ready for the
/// one create that names it.
#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p codex-router-cli --bin codex-router`, sign it with scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-router, then set CODEX_ROUTER_BINARY=target/debug/codex-router and run with --run-ignored only"]
async fn the_compiled_request_full_access_raises_and_consumes_through_host_sock() {
    use switchboard_session_registration::{SessionApprovalAction, SessionApprovalStanding};
    // Arrange: the CLI build under test, and a Host runtime enrolled with Central.
    let binary = std::env::var_os(BINARY_VARIABLE)
        .unwrap_or_else(|| panic!("{BINARY_VARIABLE} must name the built codex-router"));
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    central.seat_owner_for_session_approvals().await.unwrap();
    let parent = collaboration_central_tokio::test_support::socket_root().unwrap();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    const OPERATION: &str = "019a0000-0000-7000-8000-0000000044a1";

    // Act: the compiled CLI asks the owner to allow one full-access Claude start.
    let printed = compiled_session_command(
        &binary,
        &root,
        &runtime,
        &[
            "request-full-access",
            "--workspace",
            SESSION_WORKSPACE,
            "--create",
            OPERATION,
        ],
    )
    .await;

    // Assert: it printed the pending approval's id and the owner's Switchboard link.
    let approval_id = printed
        .lines()
        .find_map(|line| line.trim().strip_prefix("approval id:"))
        .map(str::trim)
        .unwrap_or_else(|| panic!("no approval id printed: {printed}"))
        .to_owned();
    assert!(
        printed.contains(&format!(
            "approve in Switchboard: https://sign-in.example/approvals/{approval_id}"
        )),
        "{printed}"
    );
    assert!(
        printed.contains(&format!(
            "pass fullAccessApprovalId {approval_id} on that exact conversation_create"
        )),
        "{printed}"
    );

    // Act: the owner approves at Central; the Mac reads it back over `host.sock`.
    central
        .approve_session_as_owner(&approval_id)
        .await
        .unwrap();
    let read = operator_exchange(
        &root,
        &runtime,
        crate::OperatorRequest::CheckSessionApproval {
            approval_id: approval_id.clone(),
        },
    )
    .await;

    // Assert: the same approval, approved for full access and not yet used.
    assert_eq!(
        read.classification(),
        crate::TerminalClassification::Succeeded,
        "{}",
        read.message()
    );
    let approval = read.session_approval().unwrap();
    assert_eq!(approval.approval_id, approval_id);
    assert_eq!(approval.action, SessionApprovalAction::SessionFullAccess);
    assert_eq!(approval.standing, SessionApprovalStanding::Approved);
    assert_eq!(approval.workspace_id, SESSION_WORKSPACE);

    // Act: the create it names uses that exact approval once, through the
    // registration's own full-access use over this Host's Central link.
    let scratch = collaboration_central_tokio::test_support::socket_root().unwrap();
    let registrar = switchboard_session_registration::ProviderSessionRegistration::new(
        runtime.message_system.as_ref().unwrap().central_calls(),
        super::persisted_wake_startup::test_session_key_custody(scratch.path().join("secrets")),
        Arc::new(tokio::sync::Mutex::new(
            switchboard_session_store::ProviderOperationStore::open(
                &scratch.path().join("provider-operations.sqlite"),
            )
            .await
            .unwrap(),
        )),
        Arc::new(tokio::sync::Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(scratch.path())
                .await
                .unwrap(),
        )),
        clock.clone(),
        None,
    );
    let used = registrar
        .consume_full_access(
            &approval_id.parse().unwrap(),
            &SESSION_WORKSPACE.parse().unwrap(),
            switchboard_session_registration::FullAccessRequest::Create {
                endpoint_id: "claude-local",
                operation_id: OPERATION,
                mode: "bypassPermissions",
            },
        )
        .await;

    // Assert: Central used it, and `host.sock` now reads it spent.
    assert_eq!(used, Ok(()));
    let read = operator_exchange(
        &root,
        &runtime,
        crate::OperatorRequest::CheckSessionApproval {
            approval_id: approval_id.clone(),
        },
    )
    .await;
    assert_eq!(
        read.session_approval().unwrap().standing,
        SessionApprovalStanding::Used,
        "{}",
        read.message()
    );
    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}
