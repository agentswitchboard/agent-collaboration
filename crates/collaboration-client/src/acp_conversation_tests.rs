use super::*;
use collaboration_protocol::{EndpointId, MessageText};
use std::os::unix::fs::PermissionsExt;

fn endpoint(service_id: &str) -> EndpointRef {
    EndpointRef {
        service_id: UuidIdentity::try_from(service_id.to_owned()).expect("valid service UUID"),
        endpoint_id: EndpointId::try_from("codex-local".to_owned()).expect("valid endpoint"),
    }
}

#[test]
fn acp_prompt_forwarding_preserves_exact_caller_text_without_envelope() {
    let sender = SessionRef {
        endpoint: endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f"),
        session_id: collaboration_protocol::SessionId::try_from("claude-session".to_owned())
            .expect("sender session"),
    };
    let line = "Review the implementation exactly as written.";
    let prompt = PublicPromptContent::Agent {
        sender,
        text: MessageText::try_from(line.to_owned()).expect("message text"),
    };
    let forwarded = super::conversation_prompt_text(&prompt);

    assert_eq!(forwarded, line);
}

#[test]
fn wrong_service_is_rejected_by_read_only_validation_before_session_open() {
    let observed = endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f");
    let requested = endpoint("018f47d2-24d5-7a68-b9ec-6f759c394590");
    let error = validate_conversation_endpoint(&observed, &requested)
        .expect_err("wrong service must be rejected");
    assert_eq!(
        error.to_string(),
        "invalid collaboration request: conversation endpoint belongs to another service"
    );
}

#[test]
fn public_prompt_schema_cannot_decode_router_authored_content() {
    let result = serde_json::from_value::<PublicPromptContent>(serde_json::json!({
        "kind": "router",
        "text": "internal"
    }));
    assert!(result.is_err());
}

#[test]
fn resumed_session_rejects_creation_settings_before_connection() {
    let request = ConversationCreateRequest {
        session_kind: None,
        operation_id: collaboration_protocol::OperationId::generate(),
        endpoint: endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f"),
        cwd: std::path::PathBuf::from("/tmp/project"),
        session: Some(SessionId::try_from("existing".to_owned()).expect("session ID")),
        fork: None,
        model: Some("gpt-5.6-luna".to_owned()),
        effort: None,
        access: None,
        created_by: None,
        approver: None,
        root_message_id: None,
        mode: None,
    };
    assert!(matches!(
        validate_conversation_create_request(&request),
        Err(crate::ClientError::InvalidRequest(
            "existing session cannot change creation settings"
        ))
    ));
}

#[test]
fn new_and_forked_conversations_require_local_creator_and_approver_before_setup() {
    let local_endpoint = endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f");
    let peer_endpoint = EndpointRef {
        service_id: local_endpoint.service_id.clone(),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("peer endpoint"),
    };
    let foreign_endpoint = endpoint("018f47d2-24d5-7a68-b9ec-6f759c394590");
    let local_identity = SessionRef {
        endpoint: local_endpoint.clone(),
        session_id: SessionId::try_from("caller".to_owned()).expect("session ID"),
    };
    let peer_identity = SessionRef {
        endpoint: peer_endpoint,
        session_id: SessionId::try_from("peer".to_owned()).expect("session ID"),
    };
    let foreign_identity = SessionRef {
        endpoint: foreign_endpoint,
        session_id: SessionId::try_from("foreign".to_owned()).expect("session ID"),
    };
    let request = |created_by, approver| ConversationCreateRequest {
        session_kind: None,
        operation_id: collaboration_protocol::OperationId::generate(),
        endpoint: local_endpoint.clone(),
        cwd: std::path::PathBuf::from("/tmp/project"),
        session: None,
        fork: None,
        model: Some("gpt-5.6-luna".to_owned()),
        effort: Some("low".to_owned()),
        access: Some("workspace-write".to_owned()),
        created_by,
        approver,
        root_message_id: None,
        mode: None,
    };
    assert!(matches!(
        validate_conversation_create_request(&request(None, Some(local_identity.clone()))),
        Err(ClientError::InvalidRequest(
            "new or forked conversation requires createdBy"
        ))
    ));
    assert!(matches!(
        validate_conversation_create_request(&request(Some(local_identity.clone()), None)),
        Err(ClientError::InvalidRequest(
            "new or forked conversation requires approver"
        ))
    ));
    assert!(
        validate_conversation_create_request(&request(
            Some(peer_identity.clone()),
            Some(local_identity.clone())
        ))
        .is_ok()
    );
    assert!(
        validate_conversation_create_request(&request(
            Some(local_identity.clone()),
            Some(peer_identity)
        ))
        .is_ok()
    );
    assert!(matches!(
        validate_conversation_create_request(&request(
            Some(foreign_identity),
            Some(local_identity.clone())
        )),
        Err(ClientError::InvalidRequest(
            "conversation identities belong to another service"
        ))
    ));
    assert!(
        validate_conversation_create_request(&request(
            Some(local_identity.clone()),
            Some(local_identity)
        ))
        .is_ok()
    );
}

#[test]
fn existing_session_without_creation_identities_remains_valid() {
    let request = ConversationCreateRequest {
        session_kind: None,
        operation_id: collaboration_protocol::OperationId::generate(),
        endpoint: endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f"),
        cwd: std::path::PathBuf::from("/tmp/project"),
        session: Some(SessionId::try_from("existing".to_owned()).expect("session ID")),
        fork: None,
        model: None,
        effort: Some("medium".to_owned()),
        access: None,
        created_by: None,
        approver: None,
        root_message_id: None,
        mode: None,
    };
    assert!(validate_conversation_create_request(&request).is_ok());
}

#[tokio::test]
async fn sdk_identity_preflight_fails_before_acp_discovery_or_mutation() {
    let local_endpoint = endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f");
    let foreign_endpoint = endpoint("018f47d2-24d5-7a68-b9ec-6f759c394590");
    let local_identity = SessionRef {
        endpoint: local_endpoint.clone(),
        session_id: SessionId::try_from("local".to_owned()).expect("session ID"),
    };
    let foreign_identity = SessionRef {
        endpoint: foreign_endpoint,
        session_id: SessionId::try_from("foreign".to_owned()).expect("session ID"),
    };
    for (created_by, approver) in [
        (None, Some(local_identity.clone())),
        (Some(foreign_identity), Some(local_identity.clone())),
    ] {
        let result = AcpConversation::create(
            &crate::CollaborationAccess::api(std::path::Path::new("/path-that-must-not-be-read")),
            ConversationCreateRequest {
                session_kind: None,
                operation_id: collaboration_protocol::OperationId::generate(),
                endpoint: local_endpoint.clone(),
                cwd: std::path::PathBuf::from("/tmp/project"),
                session: None,
                fork: None,
                model: Some("gpt-5.6-luna".to_owned()),
                effort: Some("low".to_owned()),
                access: Some("workspace-write".to_owned()),
                created_by,
                approver,
                root_message_id: None,
                mode: None,
            },
            &mut |_| Ok(()),
        )
        .await;
        let Err(error) = result else {
            panic!("identity preflight must precede discovery");
        };
        let (failure, target, turn_id) = error.into_parts();
        assert_eq!(failure.stage, "validation");
        assert_eq!(failure.effect, crate::OperationEffect::None);
        assert!(target.is_none());
        assert!(turn_id.is_none());
    }
}

#[test]
fn missing_final_reply_metadata_reports_output_as_not_retained() {
    let output = super::codex_final_reply_output(&serde_json::json!({"stopReason":"end_turn"}))
        .expect("older Host success remains usable");
    assert_eq!(
        serde_json::to_value(output).unwrap(),
        serde_json::json!({"kind":"unavailable","reason":"notRetained"})
    );
}

#[test]
fn resumed_prompt_failures_retain_the_known_target_for_rejection_and_post_dispatch_loss() {
    let target = SessionRef {
        endpoint: endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f"),
        session_id: SessionId::try_from("resumed-thread".to_owned()).expect("session ID"),
    };
    for source in [
        ClientError::Rejected {
            code: -32603,
            data: Some(serde_json::json!({"kind":"backendRejected"})),
        },
        ClientError::Transport(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "fixture EOF after dispatch",
        )),
    ] {
        let failure =
            crate::OperationError::after_dispatch("prompt", Some(target.clone()), None, source);
        let (_, failure_target, _) = failure.into_parts();
        assert_eq!(failure_target.as_ref(), Some(&target));
    }
}

#[tokio::test]
async fn invalid_prompt_deadline_fails_before_discovery_or_creation() {
    let endpoint = endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f");
    let sender = SessionRef {
        endpoint: endpoint.clone(),
        session_id: SessionId::try_from("sender".to_owned()).expect("session ID"),
    };
    let error = AcpConversation::create_and_prompt(
        &crate::CollaborationAccess::api(std::path::Path::new("/path-that-must-not-be-read")),
        ConversationCreatePromptRequest {
            create: ConversationCreateRequest {
                session_kind: None,
                operation_id: collaboration_protocol::OperationId::generate(),
                endpoint,
                cwd: std::path::PathBuf::from("/tmp/project"),
                session: None,
                fork: None,
                model: Some("gpt-5.6-luna".to_owned()),
                effort: Some("low".to_owned()),
                access: Some("workspace-write".to_owned()),
                created_by: Some(sender.clone()),
                approver: Some(sender.clone()),
                root_message_id: None,
                mode: None,
            },
            prompt: ConversationPromptRequest {
                message: PublicPromptContent::Agent {
                    sender,
                    text: MessageText::try_from("prompt".to_owned()).expect("message"),
                },
                effort: Some("low".to_owned()),
                timeout_seconds: 0,
            },
        },
        CancellationToken::new(),
    )
    .await
    .expect_err("invalid prompt timeout must fail before connection");
    let (failure, target, turn_id) = error.into_parts();
    assert_eq!(
        failure.message,
        "invalid collaboration request: prompt timeout must be at least one second"
    );
    assert_eq!(failure.effect, crate::OperationEffect::None);
    assert!(target.is_none());
    assert!(turn_id.is_none());
}

#[test]
fn only_write_restricted_access_creates_project_write_areas() {
    let root = std::env::temp_dir().join(format!("router-client-access-{}", uuid::Uuid::now_v7()));
    let restricted = root.join("restricted");
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&restricted).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();

    prepare_project_write_areas(&restricted, Some("write-restricted")).unwrap();
    prepare_project_write_areas(&workspace, Some("workspace-write")).unwrap();

    assert!(restricted.join("tmp").is_dir());
    assert!(restricted.join("docs/wip").is_dir());
    assert!(!workspace.join("tmp").exists());
    assert!(!workspace.join("docs").exists());
}

#[tokio::test]
async fn session_scratch_scopes_are_unique_owner_private_and_stamped_as_used() {
    let first = session_scratch_scope();
    let second = session_scratch_scope();
    assert_ne!(first, second);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("scratch").join(first);
    assert!(prepare_session_scratch(&path).await.is_ok());
    let metadata = std::fs::metadata(&path).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o077, 0);
    assert!(
        path.join(codex_native_integration::SCRATCH_LAST_USED_FILE_NAME)
            .is_file(),
        "creating a scope records its use for the scratch sweep"
    );
    assert!(root.path().join("scratch/.locks").is_dir());
}
use crate::PublicPromptContent;
use collaboration_protocol::{SessionId, UuidIdentity};

/// A creator holds its scope's lock shared while it creates and stamps the
/// folder, so the sweep's non-blocking exclusive lock fails meanwhile.
#[tokio::test]
async fn a_creator_holding_its_scope_lock_keeps_the_sweep_out() {
    use codex_native_integration::scratch_scope_test_support::hold_next_scratch_creator;
    let root = tempfile::tempdir().unwrap();
    let scratch = root.path().join("scratch");
    let folder = scratch.join("thread-root");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("notes.md"), b"kept").unwrap();
    let barrier = hold_next_scratch_creator(&folder);

    let creator_folder = folder.clone();
    let creator = tokio::spawn(async move { prepare_session_scratch(&creator_folder).await });
    let barrier = tokio::task::spawn_blocking(move || barrier.wait_until_held().map(|()| barrier))
        .await
        .unwrap()
        .unwrap();
    let sweep =
        codex_native_integration::try_lock_scratch_scope_exclusively(&scratch, "thread-root")
            .unwrap();
    let held_out = sweep.is_none();
    drop(sweep);
    barrier.release();
    creator.await.unwrap().unwrap();

    assert!(
        held_out,
        "the sweep must not lock a scope its creator holds"
    );
    assert_eq!(std::fs::read(folder.join("notes.md")).unwrap(), b"kept");
    assert!(
        folder
            .join(codex_native_integration::SCRATCH_LAST_USED_FILE_NAME)
            .is_file()
    );
}

/// Oracle: the rule the MCP schema's allOf used to express, now held only
/// server-side (D1 V20): a new Codex conversation needs model and effort; a
/// fork inherits them.
#[test]
fn new_codex_conversation_without_model_or_effort_is_refused() {
    let local_endpoint = endpoint("018f47d2-24d5-7a68-b9ec-6f759c39458f");
    let caller = SessionRef {
        endpoint: local_endpoint.clone(),
        session_id: SessionId::try_from("caller".to_owned()).expect("session ID"),
    };
    let request = |model: Option<&str>, effort: Option<&str>| ConversationCreateRequest {
        session_kind: None,
        operation_id: collaboration_protocol::OperationId::generate(),
        endpoint: local_endpoint.clone(),
        cwd: std::path::PathBuf::from("/tmp/project"),
        session: None,
        fork: None,
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        access: Some("workspace-write".to_owned()),
        created_by: Some(caller.clone()),
        approver: Some(caller.clone()),
        root_message_id: None,
        mode: None,
    };
    for (model, effort) in [
        (None, Some("low")),
        (Some("gpt-5.6-luna"), None),
        (None, None),
    ] {
        assert!(
            matches!(
                validate_conversation_create_request(&request(model, effort)),
                Err(ClientError::InvalidRequest(
                    "new conversation requires model, effort, and access"
                ))
            ),
            "{model:?} {effort:?}"
        );
    }
    assert!(
        validate_conversation_create_request(&request(Some("gpt-5.6-luna"), Some("low"))).is_ok()
    );
}
