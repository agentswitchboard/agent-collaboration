use std::{fs, os::unix::fs::PermissionsExt as _};

use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator};
use collaboration_protocol::{EndpointId, EndpointRef, SessionId, SessionRef, UuidIdentity};
use interactive_session_token_file::{InteractiveSessionTokenFiles, TokenFileError};

use super::{PersistentTokenError, PersistentTokenIssue};
use crate::SessionMcpTokenRegistry;

fn interactive_session(endpoint_id: &str, session_id: &str) -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("01960000-0000-7000-8000-000000000001".to_owned())
                .unwrap(),
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).unwrap(),
        },
        session_id: SessionId::try_from(session_id.to_owned()).unwrap(),
    }
}

fn private_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn mode(path: &std::path::Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn an_issued_token_is_private_authenticates_and_survives_registry_shutdown() {
    // Arrange
    let root = private_root();
    let ephemeral = root.path().join("agent-communication").join("mcp-tokens");
    let files = InteractiveSessionTokenFiles::new(root.path());
    let session = interactive_session("claude-local", "claude-session-1");
    let token_file = files.path_for("claude-session-1");
    let registry = SessionMcpTokenRegistry::with_stdio_token_dir(ephemeral.clone()).unwrap();

    // Act
    let issued = registry
        .issue_persistent_token(session.clone(), &files)
        .unwrap();

    // Assert
    assert_eq!(issued, PersistentTokenIssue::Minted);
    let token = fs::read_to_string(&token_file).unwrap();
    assert!(token.starts_with("sb_mcp_") && token.len() == "sb_mcp_".len() + 64);
    assert_eq!(mode(&token_file), 0o600);
    assert_eq!(mode(&files.directory()), 0o700);
    assert_eq!(
        registry.authenticate(&token),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );
    assert!(registry.session_requires_bearer_token(&session.session_id));

    registry.revoke_all();
    drop(registry);
    assert_eq!(
        fs::read_to_string(&token_file).unwrap(),
        token,
        "shutdown must never unlink a persistent interactive token"
    );

    // A fresh registry (Host restart) sweeps only its own ephemeral directory and adopts the
    // persistent file, so the same token authenticates again.
    let restarted = SessionMcpTokenRegistry::with_stdio_token_dir(ephemeral).unwrap();
    assert_eq!(
        restarted.authenticate(&token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(
        restarted
            .adopt_persistent_token(session.clone(), &files)
            .unwrap()
    );
    assert_eq!(
        restarted.authenticate(&token),
        McpTokenAuthOutcome::Authenticated(session)
    );
}

#[test]
fn re_issuing_reuses_the_same_token_instead_of_clobbering_it() {
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    let session = interactive_session("antigravity-local", "agy-1");
    let registry = SessionMcpTokenRegistry::new();
    registry
        .issue_persistent_token(session.clone(), &files)
        .unwrap();
    let first = fs::read_to_string(files.path_for("agy-1")).unwrap();

    let second_issue = registry
        .issue_persistent_token(session.clone(), &files)
        .unwrap();

    assert_eq!(second_issue, PersistentTokenIssue::Reused);
    assert_eq!(fs::read_to_string(files.path_for("agy-1")).unwrap(), first);
    assert_eq!(
        registry.authenticate(&first),
        McpTokenAuthOutcome::Authenticated(session)
    );
}

#[test]
fn a_required_session_stays_protected_without_any_bound_token() {
    // Arrange: an admitted session whose token file is missing after a restart.
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    let registry = SessionMcpTokenRegistry::new();
    let session = interactive_session("codex-local", "thread-1");

    // Act
    let newly_required = registry.require_bearer_token(&session);
    let adopted = registry
        .adopt_persistent_token(session.clone(), &files)
        .unwrap();

    // Assert
    assert!(newly_required);
    assert!(!adopted);
    assert!(!registry.has_bound_token(&session));
    assert!(registry.session_requires_bearer_token(&session.session_id));
    assert!(!registry.require_bearer_token(&session), "already required");
    registry.revoke_all();
    assert!(
        registry.session_requires_bearer_token(&session.session_id),
        "revoking tokens never lifts an admitted session's bearer requirement"
    );
    registry.release_bearer_requirement(&session);
    assert!(!registry.session_requires_bearer_token(&session.session_id));
}

#[test]
fn a_digest_bound_to_one_session_is_never_reassigned_to_another() {
    // Arrange: two sessions whose token files hold the same token.
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    let first = interactive_session("cursor-local", "Abc");
    let second = interactive_session("cursor-local", "abc");
    let registry = SessionMcpTokenRegistry::new();
    registry
        .issue_persistent_token(first.clone(), &files)
        .unwrap();
    let token = fs::read_to_string(files.path_for("Abc")).unwrap();
    files.create("abc", &token).unwrap();

    // Act
    let refused = registry.adopt_persistent_token(second.clone(), &files);

    // Assert
    assert!(matches!(
        refused,
        Err(PersistentTokenError::BoundToAnotherSession)
    ));
    assert_eq!(
        registry.authenticate(&token),
        McpTokenAuthOutcome::Authenticated(first)
    );
    assert!(!registry.has_bound_token(&second));
}

#[test]
fn unsafe_or_malformed_token_files_are_refused_not_overwritten() {
    let root = private_root();
    let files = InteractiveSessionTokenFiles::new(root.path());
    let registry = SessionMcpTokenRegistry::new();
    let valid = format!("sb_mcp_{}", "a".repeat(64));

    files.create("shared", &valid).unwrap();
    fs::set_permissions(files.path_for("shared"), fs::Permissions::from_mode(0o644)).unwrap();
    let shared = interactive_session("cursor-local", "shared");
    assert!(matches!(
        registry.adopt_persistent_token(shared.clone(), &files),
        Err(PersistentTokenError::File(TokenFileError::UnsafeFile(_)))
    ));
    assert!(matches!(
        registry.issue_persistent_token(shared, &files),
        Err(PersistentTokenError::File(TokenFileError::UnsafeFile(_)))
    ));
    assert_eq!(fs::read_to_string(files.path_for("shared")).unwrap(), valid);

    files.create("malformed", &valid).unwrap();
    fs::write(files.path_for("malformed"), "not-a-router-token").unwrap();
    assert!(matches!(
        registry.adopt_persistent_token(interactive_session("cursor-local", "malformed"), &files),
        Err(PersistentTokenError::File(TokenFileError::InvalidToken(_)))
    ));
    assert_eq!(
        registry.authenticate(&valid),
        McpTokenAuthOutcome::Rejected,
        "no refused file may bind a token"
    );
}

#[tokio::test]
async fn admission_waits_for_every_bearerless_call_that_named_the_session_before_its_mark() {
    // Arrange: two bearerless calls name the chat before it is admitted.
    let registry = SessionMcpTokenRegistry::new();
    let session = interactive_session("cursor-local", "cursor-chat-1");
    let first = registry
        .begin_bearerless_call(&session.session_id)
        .expect("not yet bearer-required");
    let second = registry
        .begin_bearerless_call(&session.session_id)
        .expect("not yet bearer-required");

    // Act: admission marks the chat, then waits for the calls that began before the mark.
    assert!(registry.require_bearer_token(&session));
    let refused_after_mark = registry.begin_bearerless_call(&session.session_id);
    let mut ended = std::pin::pin!(registry.bearerless_calls_ended(&session));
    let still_running = futures_util::poll!(ended.as_mut()).is_pending();
    drop(first);
    let one_still_running = futures_util::poll!(ended.as_mut()).is_pending();
    drop(second);

    // Assert: a call after the mark is refused, and the wait ends only with the last call.
    assert!(refused_after_mark.is_err());
    assert!(still_running);
    assert!(one_still_running);
    ended.await;
}

#[tokio::test]
async fn a_bearerless_call_naming_another_session_never_holds_admission() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let admitted = interactive_session("claude-local", "claude-chat-1");
    let other = interactive_session("claude-local", "claude-chat-2");
    let _unrelated = registry
        .begin_bearerless_call(&other.session_id)
        .expect("other session is not bearer-required");

    // Act
    registry.require_bearer_token(&admitted);

    // Assert: nothing names the admitted chat, so the wait resolves at once.
    registry.bearerless_calls_ended(&admitted).await;
}
