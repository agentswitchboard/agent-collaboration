use collaboration_contracts::SessionMcpTokenAuthenticator as _;
use collaboration_protocol::{
    EndpointId, EndpointRef, OperationId, SessionId, SessionRef, UuidIdentity,
};
use interactive_session_token_file::InteractiveSessionTokenFiles;

use crate::SessionMcpTokenRegistry;

fn chat(endpoint_id: &str, session_id: &str) -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("01960000-0000-7000-8000-000000000001".to_owned())
                .unwrap(),
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).unwrap(),
        },
        session_id: SessionId::try_from(session_id.to_owned()).unwrap(),
    }
}

#[test]
fn only_a_completed_admission_makes_a_chat_nameable_without_a_token() {
    let registry = SessionMcpTokenRegistry::new();
    let admitted = chat("claude-local", "admitted");
    let waiting = chat("claude-local", "waiting-for-approval");

    registry.require_bearer_token(&admitted);
    registry.require_bearer_token(&waiting);
    registry.admit_interactive_chat(&admitted);

    assert_eq!(
        registry.admitted_interactive_session(&admitted.session_id),
        Some(admitted)
    );
    assert_eq!(
        registry.admitted_interactive_session(&waiting.session_id),
        None
    );
}

#[test]
fn an_admitted_chat_is_answered_with_and_without_its_token_file() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        root.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let files = InteractiveSessionTokenFiles::new(root.path());
    let registry = SessionMcpTokenRegistry::new();
    let admitted = chat("codex-local", "with-a-file");

    registry.admit_interactive_chat(&admitted);
    let without_a_file = registry.admitted_interactive_session(&admitted.session_id);
    registry
        .issue_persistent_token(admitted.clone(), &files)
        .unwrap();
    let with_a_file = registry.admitted_interactive_session(&admitted.session_id);

    assert_eq!(without_a_file, Some(admitted.clone()));
    assert_eq!(with_a_file, Some(admitted));
}

#[test]
fn each_reload_replaces_the_whole_set() {
    let registry = SessionMcpTokenRegistry::new();
    let earlier_enrollment = chat("cursor-local", "earlier-enrollment");
    let current = chat("cursor-local", "current");
    registry.admit_interactive_chat(&earlier_enrollment);

    registry.replace_admitted_interactive_chats([current.clone()]);

    assert_eq!(
        registry.admitted_interactive_session(&earlier_enrollment.session_id),
        None
    );
    assert_eq!(
        registry.admitted_interactive_session(&current.session_id),
        Some(current)
    );
}

#[test]
fn a_session_with_a_router_token_is_never_answered_however_it_was_bound() {
    let registry = SessionMcpTokenRegistry::new();
    let loaded = chat("claude-local", "loaded");
    let created = chat("claude-local", "created");
    registry.replace_admitted_interactive_chats([loaded.clone(), created.clone()]);

    registry.mint_bound(loaded.clone(), None).unwrap();
    let pending = registry
        .mint_pending(created.endpoint.clone(), OperationId::generate(), None)
        .unwrap();
    assert!(registry.bind_pending(&pending.handle(), created.clone()));

    for session in [loaded, created] {
        assert_eq!(
            registry.admitted_interactive_session(&session.session_id),
            None,
            "{session:?}"
        );
    }
}

#[test]
fn a_stopped_registry_believes_nobody() {
    let registry = SessionMcpTokenRegistry::new();
    let admitted = chat("claude-local", "admitted");
    registry.admit_interactive_chat(&admitted);

    registry.revoke_all();

    assert_eq!(
        registry.admitted_interactive_session(&admitted.session_id),
        None
    );
}
