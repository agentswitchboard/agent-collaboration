//! The real CLI presents an admitted interactive session's token file, calls unproven when
//! the session has none, and refuses loudly when the file cannot be trusted.
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::ApplicationFixture;
use std::{os::unix::fs::PermissionsExt as _, path::Path, process::Output};

const SESSION: &str = "019a0000-0000-7000-8000-0000000c1001";
const TOKEN: &str = "sb_mcp_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[expect(clippy::unwrap_used, reason = "the fixture CLI must launch")]
async fn endpoints_list_as_claude_session(service_directory: &Path) -> Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(["endpoints", "list", "--json", "--service-directory"])
        .arg(service_directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env("CLAUDE_CODE_SESSION_ID", SESSION)
        .output()
        .await
        .unwrap()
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
