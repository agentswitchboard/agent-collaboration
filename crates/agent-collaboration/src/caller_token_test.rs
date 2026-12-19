use super::{caller_bearer_token, connect_with_caller_token};
use collaboration_client::{
    ClientError,
    interactive_session_token::{InteractiveSessionTokenFiles, ManagedSessionTokenFiles},
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::ApplicationFixture;
use std::{
    collections::HashMap,
    ffi::OsString,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

const SESSION: &str = "019a0000-0000-7000-8000-0000000c0001";
const OTHER_SESSION: &str = "019a0000-0000-7000-8000-0000000c0002";
const TOKEN: &str = "sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const HARNESS_TOKEN: &str =
    "sb_mcp_ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";

/// A Router root holding `agent-communication` (0700) and `mcp-tokens` (0700).
struct RouterRoot {
    root: tempfile::TempDir,
}

impl RouterRoot {
    fn new() -> Self {
        // The process temporary directory, so a sandbox that forbids the system `/tmp` still
        // runs these tests.
        let root = tempfile::tempdir().unwrap();
        // An enrolled Router root is owner-only, as `codex-router enroll` makes it.
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        for directory in ["agent-communication", "mcp-tokens"] {
            let path = root.path().join(directory);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self { root }
    }

    fn service_directory(&self) -> PathBuf {
        self.root.path().join("agent-communication")
    }

    fn token_path(&self, session: &str) -> PathBuf {
        InteractiveSessionTokenFiles::new(self.root.path()).path_for(session)
    }

    fn write_token(&self, session: &str, content: &str, mode: u32) -> PathBuf {
        let path = self.token_path(session);
        std::fs::write(&path, content).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }
}

fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let values = pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), OsString::from(*value)))
        .collect::<HashMap<_, _>>();
    move |name| values.get(name).cloned()
}

fn claude_caller(session: &str) -> impl Fn(&str) -> Option<OsString> + use<> {
    environment(&[("CLAUDE_CODE_SESSION_ID", session)])
}

#[test]
fn owner_only_token_file_answers_the_exact_token() {
    // Arrange
    let router = RouterRoot::new();
    router.write_token(SESSION, &format!("{TOKEN}\n"), 0o600);

    // Act
    let token = caller_bearer_token(&router.service_directory(), claude_caller(SESSION)).unwrap();

    // Assert
    assert_eq!(token.as_deref().map(String::as_str), Some(TOKEN));
    let other =
        caller_bearer_token(&router.service_directory(), claude_caller(OTHER_SESSION)).unwrap();
    assert!(
        other.is_none(),
        "another chat's ordinary identity must not select this token"
    );
}

#[test]
fn a_shells_provisioned_bearer_token_wins_over_the_token_file() {
    // Arrange: a per-session shell holds its own token; the admitted file holds another.
    let router = RouterRoot::new();
    router.write_token(SESSION, HARNESS_TOKEN, 0o600);
    let read = environment(&[
        ("CLAUDE_CODE_SESSION_ID", SESSION),
        ("SWITCHBOARD_MCP_BEARER_TOKEN", TOKEN),
    ]);
    let empty = environment(&[
        ("CLAUDE_CODE_SESSION_ID", SESSION),
        ("SWITCHBOARD_MCP_BEARER_TOKEN", ""),
    ]);

    // Act
    let provisioned = caller_bearer_token(&router.service_directory(), read).unwrap();
    let fallback = caller_bearer_token(&router.service_directory(), empty).unwrap();
    let without_session = caller_bearer_token(
        &router.service_directory(),
        environment(&[("SWITCHBOARD_MCP_BEARER_TOKEN", TOKEN)]),
    )
    .unwrap();

    // Assert
    assert_eq!(provisioned.as_deref().map(String::as_str), Some(TOKEN));
    assert_eq!(fallback.as_deref().map(String::as_str), Some(HARNESS_TOKEN));
    assert_eq!(without_session.as_deref().map(String::as_str), Some(TOKEN));
}

#[test]
fn missing_token_file_answers_no_token() {
    // Arrange: the session was never admitted.
    let router = RouterRoot::new();

    // Act
    let token = caller_bearer_token(&router.service_directory(), claude_caller(SESSION)).unwrap();

    // Assert
    assert!(token.is_none());
}

#[test]
fn group_or_world_readable_token_file_fails_naming_the_path_not_the_token() {
    for mode in [0o644, 0o640, 0o604] {
        // Arrange
        let router = RouterRoot::new();
        let path = router.write_token(SESSION, TOKEN, mode);

        // Act
        let error = caller_bearer_token(&router.service_directory(), claude_caller(SESSION))
            .expect_err("a readable token file must not be used");

        // Assert
        let message = error.to_string();
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("0600"), "{message}");
        assert!(
            message.contains(&format!("Remove {}", path.display())),
            "{message}"
        );
        assert!(message.contains("codex-router session admit"), "{message}");
        assert!(!message.contains(TOKEN), "{message}");
    }
}

#[test]
fn symlinked_token_file_fails_even_when_its_target_is_owner_only() {
    // Arrange
    let router = RouterRoot::new();
    let target = router.write_token(OTHER_SESSION, TOKEN, 0o600);
    let link = router.token_path(SESSION);
    std::os::unix::fs::symlink(&target, &link).unwrap();

    // Act
    let error = caller_bearer_token(&router.service_directory(), claude_caller(SESSION))
        .expect_err("a symlinked token file must not be used");

    // Assert
    let message = error.to_string();
    assert!(message.contains(&link.display().to_string()), "{message}");
    assert!(message.contains("not a symlink"), "{message}");
    assert!(!message.contains(TOKEN), "{message}");
}

#[test]
fn service_directory_outside_the_router_layout_answers_no_token() {
    // Arrange: a token sits beside a directory that is not `agent-communication`.
    let router = RouterRoot::new();
    router.write_token(SESSION, TOKEN, 0o600);
    let elsewhere = router.root.path().join("custom-service");
    std::fs::create_dir(&elsewhere).unwrap();

    // Act
    let token = caller_bearer_token(&elsewhere, claude_caller(SESSION)).unwrap();

    // Assert
    assert!(token.is_none());
}

#[test]
fn a_managed_token_wins_over_a_persistent_token_and_the_environment_wins_over_both() {
    let router = RouterRoot::new();
    let service = router.service_directory();
    router.write_token(SESSION, TOKEN, 0o600);
    ManagedSessionTokenFiles::new(&service)
        .write_atomic_replace(SESSION, HARNESS_TOKEN)
        .unwrap();

    let managed = caller_bearer_token(&service, claude_caller(SESSION)).unwrap();
    let explicit = caller_bearer_token(
        &service,
        environment(&[
            ("CLAUDE_CODE_SESSION_ID", SESSION),
            ("SWITCHBOARD_MCP_BEARER_TOKEN", TOKEN),
        ]),
    )
    .unwrap();

    assert_eq!(managed.as_deref().map(String::as_str), Some(HARNESS_TOKEN));
    assert_eq!(explicit.as_deref().map(String::as_str), Some(TOKEN));
}

#[test]
fn a_refused_managed_file_cannot_fall_back_to_a_persistent_token() {
    let router = RouterRoot::new();
    let service = router.service_directory();
    router.write_token(SESSION, TOKEN, 0o600);
    let managed = ManagedSessionTokenFiles::new(&service)
        .write_atomic_replace(SESSION, HARNESS_TOKEN)
        .unwrap();
    std::fs::write(&managed, "malformed").unwrap();

    let error = caller_bearer_token(&service, claude_caller(SESSION)).unwrap_err();

    let message = error.to_string();
    assert!(
        message.contains(&managed.display().to_string()),
        "{message}"
    );
    assert!(message.contains("restore the managed session"), "{message}");
    assert!(!message.contains("session admit"), "{message}");
    assert!(!message.contains(TOKEN), "{message}");
}

#[test]
fn managed_discovery_works_with_a_custom_service_directory() {
    let service = tempfile::tempdir().unwrap();
    ManagedSessionTokenFiles::new(service.path())
        .write_atomic_replace(SESSION, TOKEN)
        .unwrap();

    let token = caller_bearer_token(service.path(), claude_caller(SESSION)).unwrap();

    assert_eq!(token.as_deref().map(String::as_str), Some(TOKEN));
}

#[test]
fn codex_thread_id_selects_its_managed_session_token() {
    let router = RouterRoot::new();
    let service = router.service_directory();
    router.write_token(OTHER_SESSION, HARNESS_TOKEN, 0o600);
    let managed = ManagedSessionTokenFiles::new(&service)
        .write_atomic_replace(SESSION, TOKEN)
        .unwrap();

    let sidekick =
        caller_bearer_token(&service, environment(&[("CODEX_THREAD_ID", SESSION)])).unwrap();
    let interactive =
        caller_bearer_token(&service, environment(&[("CODEX_THREAD_ID", OTHER_SESSION)])).unwrap();

    assert_eq!(
        managed,
        service.join("mcp-tokens/managed-199e6eaad11cf1df5f24013fd2e094543179953527a8f70b4a073b1d1748370e.token")
    );
    assert_eq!(sidekick.as_deref().map(String::as_str), Some(TOKEN));
    assert_eq!(
        interactive.as_deref().map(String::as_str),
        Some(HARNESS_TOKEN)
    );
}

#[test]
fn switchboard_session_id_override_selects_that_sessions_file() {
    // Arrange: the harness names one session, the override another; each has its own token.
    let router = RouterRoot::new();
    router.write_token(SESSION, HARNESS_TOKEN, 0o600);
    router.write_token(OTHER_SESSION, TOKEN, 0o600);
    let read = environment(&[
        ("CLAUDE_CODE_SESSION_ID", SESSION),
        ("SWITCHBOARD_SESSION_ID", OTHER_SESSION),
    ]);

    // Act
    let token = caller_bearer_token(&router.service_directory(), read).unwrap();

    // Assert
    assert_eq!(token.as_deref().map(String::as_str), Some(TOKEN));
}

#[test]
fn malformed_token_content_fails_locally_before_any_call() {
    for content in ["sb_mcp_short", "not-a-token", ""] {
        // Arrange
        let router = RouterRoot::new();
        let path = router.write_token(SESSION, content, 0o600);

        // Act
        let error = caller_bearer_token(&router.service_directory(), claude_caller(SESSION))
            .expect_err("malformed content must not be presented");

        // Assert
        let message = error.to_string();
        assert!(
            message.contains("does not hold a Router session token"),
            "{message}"
        );
        assert!(
            message.contains(&format!("Remove {}", path.display())),
            "{message}"
        );
    }
}

#[test]
fn a_token_directory_that_is_a_symlink_fails_loudly() {
    // Arrange
    let router = RouterRoot::new();
    let elsewhere = tempfile::tempdir().unwrap();
    let directory = router.root.path().join("mcp-tokens");
    std::fs::remove_dir(&directory).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), &directory).unwrap();

    // Act
    let error = caller_bearer_token(&router.service_directory(), claude_caller(SESSION))
        .expect_err("a redirected token directory must not be trusted");

    // Assert
    let message = error.to_string();
    assert!(message.contains("0700"), "{message}");
    assert!(
        message.contains(&directory.display().to_string()),
        "{message}"
    );
}

#[test]
fn unresolved_or_unsafe_caller_answers_no_token() {
    // Arrange: an odd session ID only names its own hashed file, never another path.
    let router = RouterRoot::new();
    router.write_token(SESSION, TOKEN, 0o600);
    let ambiguous = environment(&[
        ("CLAUDE_CODE_SESSION_ID", SESSION),
        ("CODEX_THREAD_ID", SESSION),
    ]);

    // Act
    let missing = caller_bearer_token(&router.service_directory(), environment(&[])).unwrap();
    let ambiguous = caller_bearer_token(&router.service_directory(), ambiguous).unwrap();
    let escaping = caller_bearer_token(
        &router.service_directory(),
        claude_caller(&format!("../mcp-tokens/{SESSION}")),
    )
    .unwrap();

    // Assert
    assert!(missing.is_none());
    assert!(ambiguous.is_none());
    assert!(escaping.is_none());
}

fn served_router(service_directory: &Path) -> ServedCollaborationApi {
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-0000000c0003",
        "019a0000-0000-7000-8000-0000000c0004",
    )
    .unwrap()
    .build();
    ServedCollaborationApi::start(service_directory, application).unwrap()
}

#[tokio::test]
async fn admitted_caller_presents_its_token_to_the_served_api() {
    // Arrange: the served API has no session authenticator, so it refuses any bearer token
    // it receives and serves unproven callers. A refusal therefore proves the header arrived.
    let router = RouterRoot::new();
    let served = served_router(&router.service_directory());
    router.write_token(SESSION, TOKEN, 0o600);

    // Act
    let admitted = connect_with_caller_token(&router.service_directory(), claude_caller(SESSION))
        .await
        .unwrap();
    let never_admitted =
        connect_with_caller_token(&router.service_directory(), claude_caller(OTHER_SESSION))
            .await
            .unwrap();

    // Assert
    let refused = admitted.list_endpoints().await;
    assert!(
        matches!(refused, Err(ClientError::Protocol(message)) if message.starts_with("API refused the session bearer token")),
        "{refused:?}"
    );
    never_admitted.list_endpoints().await.unwrap();
    served.stop().await.unwrap();
}

#[tokio::test]
async fn refused_token_file_fails_the_connect_before_any_call() {
    // Arrange
    let router = RouterRoot::new();
    let served = served_router(&router.service_directory());
    router.write_token(SESSION, TOKEN, 0o644);

    // Act
    let refused =
        connect_with_caller_token(&router.service_directory(), claude_caller(SESSION)).await;

    // Assert
    let Err(ClientError::Discovery { stage, source }) = refused else {
        panic!("a readable token file must fail the connect");
    };
    assert_eq!(stage, "caller-session-token");
    assert!(source.to_string().contains("0600"), "{source}");
    assert!(!source.to_string().contains(TOKEN), "{source}");
    served.stop().await.unwrap();
}
