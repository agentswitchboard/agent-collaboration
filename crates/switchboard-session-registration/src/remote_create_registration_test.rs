//! Unit tests for `remote_create_registration` owner attribution and refusal rules.

use central_link_protocol::session_create_rpc::{
    CreateRemoteSessionRefusal, ExecuteCreateSession, RemoteCreateCreator, RemoteSessionAccess,
};
use collaboration_protocol::{EndpointId, EndpointRef, ProviderIdentity, UuidIdentity};
use fleet_identity_protocol::{HarnessKind, SessionCreateGrant};
use workspace_ids::{CentralSessionId, WorkspaceId};

use super::build_local_create_request;

fn sample_endpoint() -> EndpointRef {
    EndpointRef {
        service_id: UuidIdentity::try_from("019c0000-0000-7000-8000-000000000901".to_owned())
            .expect("service id"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
    }
}

fn sample_execute_request(creator: RemoteCreateCreator) -> ExecuteCreateSession {
    ExecuteCreateSession {
        operation_id: "019c0000-0000-7000-8000-000000000911".to_owned(),
        agent_program: HarnessKind::Claude,
        workspace_id: WorkspaceId::try_from("019c0000-0000-7000-8000-000000000902".to_owned())
            .expect("workspace id"),
        working_directory: "/tmp".to_owned(),
        work_roots: Vec::new(),
        access: RemoteSessionAccess::WriteRestricted,
        mode: "default".to_owned(),
        model: None,
        effort: None,
        fast: None,
        creator,
        grant: SessionCreateGrant::from_bytes(&[7u8; 32]),
    }
}

#[test]
fn remote_owner_create_refuses_when_target_mac_has_no_resolved_owner_human_id() {
    let endpoint = sample_endpoint();
    let request = sample_execute_request(RemoteCreateCreator::Owner {});

    for missing in [None, Some(""), Some("   \t  ")] {
        let refusal = build_local_create_request(&endpoint, missing, &request)
            .expect_err("unresolved owner_human_id must fail closed");
        match refusal {
            CreateRemoteSessionRefusal::ExecutionFailed { message } => {
                assert!(
                    message.contains("no resolved owner identity"),
                    "unexpected refusal message: {message}"
                );
            }
            other => panic!("expected ExecutionFailed refusal, got {other:?}"),
        }
    }
}

#[test]
fn remote_owner_create_persists_resolved_owner_human_id_without_fallback() {
    let endpoint = sample_endpoint();
    let request = sample_execute_request(RemoteCreateCreator::Owner {});
    let expected =
        ProviderIdentity::try_human("owner-human-mac-b".to_owned()).expect("owner identity");

    let built = build_local_create_request(&endpoint, Some("owner-human-mac-b"), &request)
        .expect("resolved owner_human_id must succeed");
    assert_eq!(built.created_by, expected);
    assert_eq!(built.approver, expected);

    // Valid nonblank opaque HumanIds with surrounding whitespace must be preserved verbatim.
    let opaque_with_space = " owner-with-space ";
    let expected_opaque =
        ProviderIdentity::try_human(opaque_with_space.to_owned()).expect("opaque owner identity");
    let built_opaque = build_local_create_request(&endpoint, Some(opaque_with_space), &request)
        .expect("nonblank opaque owner_human_id must succeed verbatim");
    assert_eq!(built_opaque.created_by, expected_opaque);
    assert_eq!(built_opaque.approver, expected_opaque);
}

#[test]
fn remote_parent_create_succeeds_without_owner_human_id_using_central_parent_attribution() {
    let endpoint = sample_endpoint();
    let parent_id = CentralSessionId::try_from("019c0000-0000-7000-8000-000000000999".to_owned())
        .expect("central session id");
    let request = sample_execute_request(RemoteCreateCreator::ParentSession {
        parent_central_session_id: parent_id.clone(),
    });
    let expected = ProviderIdentity::try_human(format!("central-parent:{}", parent_id.as_str()))
        .expect("parent attribution");

    let built = build_local_create_request(&endpoint, None, &request)
        .expect("remote parent create should not require owner_human_id");
    assert_eq!(built.created_by, expected);
    assert_eq!(built.approver, expected);
}
