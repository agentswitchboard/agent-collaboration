//! The real CLI discovers caller bearers and presents them to the served collaboration API.
use collaboration_client::interactive_session_token::ManagedSessionTokenFiles;
use collaboration_mcp::test_support::{ServedCollaborationApi, TestServeOptions};
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use collaboration_service::{
    ApplicationFixture, PendingCreateTokenCustody, SessionMcpTokenRegistry,
};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt as _, path::Path, process::Output, sync::Arc};

const SESSION: &str = "019a0000-0000-7000-8000-0000000c1001";
const TOKEN: &str = "sb_mcp_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn endpoints_list_as_claude_session(service_directory: &Path) -> Output {
    run_as_session(
        service_directory,
        "CLAUDE_CODE_SESSION_ID",
        ["endpoints", "list"],
    )
    .await
}

#[expect(clippy::unwrap_used, reason = "the fixture CLI must launch")]
async fn run_as_session(
    service_directory: &Path,
    identity_variable: &str,
    command: [&str; 2],
) -> Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(command)
        .args(["--json", "--service-directory"])
        .arg(service_directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("SWITCHBOARD_MCP_BEARER_TOKEN")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env(identity_variable, SESSION)
        .kill_on_drop(true)
        .output()
        .await
        .unwrap()
}

#[tokio::test]
async fn managed_create_leaves_the_cli_without_a_bearer_on_the_real_collaboration_router() {
    // Use workspace scratch when the test runner's temp directory is too long for a Unix socket.
    let mut socket_root = std::env::temp_dir().canonicalize().unwrap();
    if socket_root.as_os_str().len() > 80 {
        socket_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tmp")
            .canonicalize()
            .unwrap();
    }
    let service = tempfile::Builder::new()
        .prefix("mt")
        .rand_bytes(5)
        .tempdir_in(socket_root)
        .unwrap();
    std::fs::set_permissions(service.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let registry = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(service.path().join("mcp-tokens")).unwrap(),
    );
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-0000000c1002",
        "019a0000-0000-7000-8000-0000000c1003",
    )
    .unwrap()
    .with_clock(Arc::new(router_clock::ManualClock::new(Default::default())))
    .build();
    let endpoint = EndpointRef {
        service_id: application.service_id().clone(),
        endpoint_id: "antigravity-local".to_owned().try_into().unwrap(),
    };
    let caller = SessionRef {
        endpoint: endpoint.clone(),
        session_id: SESSION.to_owned().try_into().unwrap(),
    };
    let (_, custody) = PendingCreateTokenCustody::mint_for_create(
        Some(&registry),
        endpoint,
        OperationId::generate(),
    )
    .unwrap();
    let lease = custody.settle_for_activation(caller.clone(), true).unwrap();
    let served = ServedCollaborationApi::start_with(
        service.path(),
        application,
        TestServeOptions {
            mcp_token_authenticator: Some(Arc::clone(&registry) as _),
            ..TestServeOptions::default()
        },
    )
    .unwrap();

    assert!(
        ManagedSessionTokenFiles::new(service.path())
            .read(SESSION)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        std::fs::read_dir(service.path().join("mcp-tokens"))
            .unwrap()
            .count(),
        0
    );
    let live = run_as_session(
        service.path(),
        "ANTIGRAVITY_CONVERSATION_ID",
        ["endpoints", "list"],
    )
    .await;
    assert!(live.status.success(), "the served Router must be reachable");

    // Approval commands preserve the Router's caller refusal, whereas the
    // message command below also reports a dead socket as transportUnavailable.
    let approvals = run_as_session(
        service.path(),
        "ANTIGRAVITY_CONVERSATION_ID",
        ["approval", "list"],
    )
    .await;
    assert_eq!(approvals.status.code(), Some(3));
    let refused: Value = serde_json::from_slice(&approvals.stdout).unwrap();
    assert_eq!(refused["kind"], "refused");
    assert_eq!(refused["value"]["kind"], "authenticationRequired");

    let bearerless = run_as_session(
        service.path(),
        "ANTIGRAVITY_CONVERSATION_ID",
        ["message", "inbox"],
    )
    .await;
    assert_eq!(bearerless.status.code(), Some(3));
    let refusal: Value = serde_json::from_slice(&bearerless.stdout).unwrap();
    assert_eq!(
        refusal["value"]["kind"],
        json!("transportUnavailable"),
        "{refusal}"
    );

    assert!(registry.revoke_lease(&caller, &lease));
    served.stop().await.unwrap();
}

#[expect(clippy::unwrap_used, reason = "the fixture directory must be created")]
fn private_directory(path: &Path) {
    std::fs::create_dir(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[expect(clippy::unwrap_used, reason = "the fixture token file must be written")]
fn write_token(path: &Path, mode: u32) {
    std::fs::write(path, TOKEN).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn cli_presents_refuses_or_omits_the_session_token_by_its_file() {
    // Arrange: `<router_root>/agent-communication` served with no session authenticator, so
    // a presented token is refused with 401 while an unproven caller is served.
    let router_root = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(router_root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let service_directory = router_root.path().join("agent-communication");
    let token_directory = router_root.path().join("mcp-tokens");
    private_directory(&service_directory);
    private_directory(&token_directory);
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-0000000c1002",
        "019a0000-0000-7000-8000-0000000c1003",
    )
    .unwrap()
    .build();
    let served = ServedCollaborationApi::start(&service_directory, application).unwrap();
    let token_path =
        collaboration_client::interactive_session_token::InteractiveSessionTokenFiles::new(
            router_root.path(),
        )
        .path_for(SESSION);

    // Act + Assert: never admitted, so no file and an unproven call that succeeds.
    let unproven = endpoints_list_as_claude_session(&service_directory).await;
    assert_eq!(
        unproven.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&unproven.stderr)
    );
    assert!(unproven.stderr.is_empty());

    // Act + Assert: an owner-only file is presented, and the server saw it.
    write_token(&token_path, 0o600);
    let presented = endpoints_list_as_claude_session(&service_directory).await;
    assert_eq!(presented.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&presented.stdout);
    assert!(
        stdout.contains("API refused the session bearer token"),
        "{stdout}"
    );
    assert!(!stdout.contains(TOKEN));

    // Act + Assert: a group-readable file is refused before any call, naming the path.
    std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let refused = endpoints_list_as_claude_session(&service_directory).await;
    assert_eq!(refused.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains(&token_path.display().to_string()),
        "{stderr}"
    );
    assert!(stderr.contains("codex-router session admit"), "{stderr}");
    assert!(
        stderr.contains(&format!("Remove {}", token_path.display())),
        "{stderr}"
    );
    assert!(!stderr.contains(TOKEN));
    assert!(!String::from_utf8_lossy(&refused.stdout).contains(TOKEN));

    served.stop().await.unwrap();
}
