//! A full-access request names exactly the endpoint and mode the create or
//! settings guard later compares, and an agent with no full-access mode is
//! refused before anything reaches Central.
use super::full_access_input;
use crate::FullAccessTargetRequest;
use switchboard_session_registration::FullAccessTargetInput;

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c0f1";

#[test]
fn a_claude_create_names_its_endpoint_operation_and_bypass_mode() {
    let input = full_access_input(
        WORKSPACE,
        "claude",
        &FullAccessTargetRequest::Create {
            operation_id: "create-op-1".to_owned(),
        },
        Some(&"ship it".to_owned()),
    )
    .unwrap();
    assert_eq!(input.workspace_id, WORKSPACE);
    assert_eq!(input.note.as_deref(), Some("ship it"));
    assert_eq!(
        input.target,
        FullAccessTargetInput::Create {
            endpoint_id: "claude-local".to_owned(),
            operation_id: "create-op-1".to_owned(),
            mode: "bypassPermissions".to_owned(),
        }
    );
}

#[test]
fn a_claude_elevation_names_its_session_and_bypass_mode() {
    let input = full_access_input(
        WORKSPACE,
        "claude",
        &FullAccessTargetRequest::Elevate {
            central_session_id: "019f0000-0000-7000-8000-00000000c0f2".to_owned(),
            session_id: "chat-1".to_owned(),
        },
        None,
    )
    .unwrap();
    assert_eq!(
        input.target,
        FullAccessTargetInput::Elevate {
            central_session_id: "019f0000-0000-7000-8000-00000000c0f2".to_owned(),
            agent_session_id: "chat-1".to_owned(),
            mode: "bypassPermissions".to_owned(),
        }
    );
}

#[test]
fn agents_without_a_full_access_mode_or_unknown_harnesses_are_refused() {
    let create = FullAccessTargetRequest::Create {
        operation_id: "create-op-1".to_owned(),
    };
    assert!(
        full_access_input(WORKSPACE, "acp-demo-local", &create, None)
            .unwrap_err()
            .contains("custom")
    );
    for harness in ["cursor", "antigravity", "codex", "gemini"] {
        assert!(
            full_access_input(WORKSPACE, harness, &create, None).is_err(),
            "{harness}"
        );
    }
}
