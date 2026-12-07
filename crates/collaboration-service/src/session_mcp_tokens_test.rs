use std::{fs, sync::Arc};

use collaboration_contracts::{
    McpTokenAuthOutcome, SessionMcpTokenAuthenticator, SessionTokenAtCreation, SessionTokenIssuance,
};
use collaboration_protocol::{
    EndpointId, EndpointRef, OperationId, SessionId, SessionRef, UuidIdentity,
};

use super::{PendingMcpTokenGuard, SessionMcpTokenRegistry};

fn test_endpoint() -> EndpointRef {
    EndpointRef {
        service_id: UuidIdentity::try_from("01960000-0000-7000-8000-000000000001".to_owned())
            .expect("valid uuid"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("valid endpoint"),
    }
}

fn test_session(id: &str) -> SessionRef {
    SessionRef {
        endpoint: test_endpoint(),
        session_id: SessionId::try_from(id.to_owned()).expect("valid session id"),
    }
}

#[test]
fn pending_token_awaits_before_bind_authenticates_after_bind_and_revokes_cleanly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let token_dir = dir.path().join("mcp-tokens");
    let registry =
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("registry");

    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), Some(&token_dir))
        .expect("mint pending");
    let raw_token = pending.bearer_token().to_owned();
    assert!(raw_token.starts_with("sb_mcp_"));
    assert_eq!(raw_token.len(), "sb_mcp_".len() + 64);
    assert!(!format!("{pending:?}").contains(&raw_token));
    assert!(!format!("{registry:?}").contains(&raw_token));

    let token_file = pending
        .stdio_token_file()
        .expect("stdio token file")
        .to_path_buf();
    assert_eq!(fs::read_to_string(&token_file).expect("read"), raw_token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir_mode = fs::metadata(&token_dir)
            .expect("dir meta")
            .permissions()
            .mode()
            & 0o777;
        let file_mode = fs::metadata(&token_file)
            .expect("file meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
    }

    assert!(
        matches!(
            registry.authenticate(&raw_token),
            McpTokenAuthOutcome::AwaitingBind(_)
        ),
        "pending token must wait for its bind, never authenticate before it"
    );

    let session = test_session("session-alpha");
    assert!(registry.bind_pending(&pending.handle(), session.clone()));
    assert_eq!(
        registry.authenticate(&raw_token),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );

    registry.revoke_session(&session);
    assert_eq!(
        registry.authenticate(&raw_token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(!token_file.exists(), "revocation must unlink 0600 file");
}

#[test]
fn mint_bound_rotates_and_revokes_prior_run_token_and_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let token_dir = dir.path().join("mcp-tokens");
    let registry =
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("registry");
    let session = test_session("session-beta");

    let first = registry
        .mint_bound(session.clone(), Some(&token_dir))
        .expect("first bound");
    let first_token = first.bearer_token().to_owned();
    let first_file = first.stdio_token_file().expect("first file").to_path_buf();
    assert!(!format!("{first:?}").contains(&first_token));
    assert_eq!(
        registry.authenticate(&first_token),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );

    let second = registry
        .mint_bound(session.clone(), Some(&token_dir))
        .expect("second bound");
    let second_token = second.bearer_token().to_owned();
    let second_file = second
        .stdio_token_file()
        .expect("second file")
        .to_path_buf();
    assert_ne!(first_token, second_token);
    assert_eq!(
        registry.authenticate(&first_token),
        McpTokenAuthOutcome::Rejected,
        "prior run token must be revoked on reload"
    );
    assert!(!first_file.exists(), "prior token file must be unlinked");
    assert_eq!(
        registry.authenticate(&second_token),
        McpTokenAuthOutcome::Authenticated(session)
    );
    assert!(second_file.exists());
}

#[test]
fn pending_guard_revokes_on_drop_without_bind_and_startup_sweep_cleans_stale_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let token_dir = dir.path().join("mcp-tokens");
    fs::create_dir_all(&token_dir).expect("mkdir");
    let stale = token_dir.join("mcp-00112233445566778899aabbccddeeff.token");
    fs::write(&stale, "old-secret").expect("write stale");
    let persistent = token_dir.join(interactive_session_token_file::token_file_name("chat-1"));
    fs::write(&persistent, "admitted-session-token").expect("write persistent");

    let registry =
        Arc::new(SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("boot"));
    assert!(
        !stale.exists(),
        "startup sweep must remove stale token files"
    );
    assert!(
        persistent.exists(),
        "startup sweep must never remove an admitted session's persistent token file"
    );

    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), Some(&token_dir))
        .expect("mint pending");
    let file = pending.stdio_token_file().expect("file").to_path_buf();
    let guard = PendingMcpTokenGuard::new(Arc::clone(&registry), pending.handle());
    assert!(file.exists());
    drop(guard);
    assert!(!file.exists(), "dropping guard must unlink pending file");
    assert!(!registry.bind_pending(&pending.handle(), test_session("late-bind")));
}

#[tokio::test]
async fn session_token_at_creation_reports_issued_without_rotating_bound_token() {
    let registry = SessionMcpTokenRegistry::new();
    let session = test_session("session-gamma");
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let token = pending.bearer_token().to_owned();
    assert!(registry.bind_pending(&pending.handle(), session.clone()));

    let outcome = registry.request(&session).await;
    assert_eq!(outcome, SessionTokenIssuance::Issued);
    assert_eq!(
        registry.authenticate(&token),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );

    // After revocation, SessionTokenAtCreation::request fails closed (never mints a fallback token).
    registry.revoke_session(&session);
    assert_eq!(
        registry.request(&session).await,
        SessionTokenIssuance::NotIssued(
            collaboration_contracts::SessionTokenNotIssued::Unavailable
        )
    );
    assert!(!registry.has_bound_token(&session));
}

#[test]
fn stale_generation_lease_revocation_never_clobbers_successor_generation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let token_dir = dir.path().join("mcp-tokens");
    let registry =
        Arc::new(SessionMcpTokenRegistry::with_stdio_token_dir(token_dir).expect("registry"));
    let session = test_session("session-gen-safety");

    let gen1 = registry
        .mint_bound(session.clone(), registry.stdio_token_dir())
        .expect("mint gen 1");
    let gen1_lease = gen1.lease();
    let gen1_token = gen1.bearer_token().to_owned();
    let gen1_file = gen1.stdio_token_file().expect("gen 1 file").to_path_buf();

    let gen2 = registry
        .mint_bound(session.clone(), registry.stdio_token_dir())
        .expect("mint gen 2");
    let gen2_lease = gen2.lease();
    let gen2_token = gen2.bearer_token().to_owned();
    let gen2_file = gen2.stdio_token_file().expect("gen 2 file").to_path_buf();

    assert_eq!(
        registry.authenticate(&gen1_token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(!gen1_file.exists());

    // Late revocation of gen 1's lease must be a no-op and keep gen 2 live.
    assert!(!registry.revoke_lease(&session, &gen1_lease));
    assert_eq!(
        registry.authenticate(&gen2_token),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );
    assert!(gen2_file.exists());

    // Revoking gen 2's exact lease revokes gen 2 and unlinks its 0600 file.
    assert!(registry.revoke_lease(&session, &gen2_lease));
    assert_eq!(
        registry.authenticate(&gen2_token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(!gen2_file.exists());
}

#[test]
fn generation_custody_adopt_initial_lease_revokes_only_initial_generation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(dir.path().to_path_buf()).expect("registry"),
    );
    let session = test_session("adopt-initial-gen");
    let (prepared_gen1, pending) = crate::PendingCreateTokenCustody::mint_for_create(
        Some(&registry),
        session.endpoint.clone(),
        OperationId::try_from("019c0000-0000-7000-8000-000000000099".to_owned()).expect("op"),
    )
    .expect("mint pending");
    let prepared_gen1 = prepared_gen1.expect("prepared gen1");
    let file_gen1 = prepared_gen1.stdio_token_file.expect("file gen1");
    let lease_gen1 = pending.settle(Some(session.clone())).expect("bound lease");

    let mut custody =
        crate::GenerationTokenCustody::new(Some(Arc::clone(&registry)), session.clone());
    custody.adopt_active_lease(1, lease_gen1);
    assert_eq!(
        registry.authenticate(prepared_gen1.bearer_token.as_str()),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );
    assert!(file_gen1.exists());

    // Retiring generation 1 immediately revokes the initial created token & unlinks its 0600 file.
    custody.revoke_generation(1);
    assert_eq!(
        registry.authenticate(prepared_gen1.bearer_token.as_str()),
        McpTokenAuthOutcome::Rejected
    );
    assert!(!file_gen1.exists());

    // Re-adopting a gen 1 lease, restoring gen 2, then retiring stale gen 1 must leave gen 2 live.
    let (prepared_gen1b, pending_b) = crate::PendingCreateTokenCustody::mint_for_create(
        Some(&registry),
        session.endpoint.clone(),
        OperationId::try_from("019c0000-0000-7000-8000-00000000009a".to_owned()).expect("op"),
    )
    .expect("mint pending b");
    let lease_gen1b = pending_b.settle(Some(session.clone())).expect("bound b");
    custody.adopt_active_lease(1, lease_gen1b);
    let (prepared_gen2, _revoker_gen2) = custody
        .mint_for_restore(2)
        .expect("mint gen2")
        .expect("gen2 credential");
    let file_gen2 = prepared_gen2.stdio_token_file.expect("file gen2");
    custody.revoke_generation(1);
    assert_eq!(
        registry.authenticate(prepared_gen1b.expect("b").bearer_token.as_str()),
        McpTokenAuthOutcome::Rejected
    );
    assert_eq!(
        registry.authenticate(prepared_gen2.bearer_token.as_str()),
        McpTokenAuthOutcome::Authenticated(session)
    );
    assert!(file_gen2.exists());
}

#[test]
fn settle_for_activation_binds_only_when_live_session_is_retained() {
    let dir = tempfile::tempdir().expect("tempdir");
    let registry = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(dir.path().to_path_buf()).expect("registry"),
    );
    let session = test_session("settle-for-activation");

    // Non-retained activation revokes immediately and returns None.
    let (prepared_invalid, custody_invalid) = crate::PendingCreateTokenCustody::mint_for_create(
        Some(&registry),
        session.endpoint.clone(),
        OperationId::try_from("019c0000-0000-7000-8000-00000000009b".to_owned()).expect("op"),
    )
    .expect("mint invalid");
    let prepared_invalid = prepared_invalid.expect("prepared invalid");
    let file_invalid = prepared_invalid.stdio_token_file.expect("file invalid");
    assert!(
        custody_invalid
            .settle_for_activation(session.clone(), false)
            .is_none()
    );
    assert_eq!(
        registry.authenticate(prepared_invalid.bearer_token.as_str()),
        McpTokenAuthOutcome::Rejected
    );
    assert!(!file_invalid.exists());

    // Retained activation binds and returns the active lease.
    let (prepared_live, custody_live) = crate::PendingCreateTokenCustody::mint_for_create(
        Some(&registry),
        session.endpoint.clone(),
        OperationId::try_from("019c0000-0000-7000-8000-00000000009c".to_owned()).expect("op"),
    )
    .expect("mint live");
    let prepared_live = prepared_live.expect("prepared live");
    let file_live = prepared_live.stdio_token_file.expect("file live");
    let lease = custody_live
        .settle_for_activation(session.clone(), true)
        .expect("bound lease");
    assert_eq!(
        registry.authenticate(prepared_live.bearer_token.as_str()),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );
    assert!(file_live.exists());
    registry.revoke_lease(&session, &lease);
    assert_eq!(
        registry.authenticate(prepared_live.bearer_token.as_str()),
        McpTokenAuthOutcome::Rejected
    );
    assert!(!file_live.exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_stdio_token_directory_is_refused_and_its_target_left_unchanged() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().expect("tempdir");
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    fs::set_permissions(elsewhere.path(), fs::Permissions::from_mode(0o755)).expect("mode");
    let token_dir = root.path().join("mcp-tokens");
    std::os::unix::fs::symlink(elsewhere.path(), &token_dir).expect("symlink");

    let refused = SessionMcpTokenRegistry::with_stdio_token_dir(token_dir);

    assert!(refused.is_err());
    assert_eq!(
        fs::metadata(elsewhere.path())
            .expect("target")
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
}
