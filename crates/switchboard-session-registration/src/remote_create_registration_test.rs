//! Unit tests for `remote_create_registration` creator attribution.

use central_link_protocol::session_create_rpc::{
    ExecuteCreateSession, RemoteCreateCreator, RemoteSessionAccess,
};
use collaboration_protocol::{EndpointId, EndpointRef, ProviderIdentity, UuidIdentity};
use fleet_identity_protocol::{HarnessKind, SessionCreateGrant};
use workspace_ids::{CentralSessionId, PersonId, WorkspaceId};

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

/// DA-R5: a signed-in Person's create is recorded as that Sign-in Person for
/// both `created_by` and `approver`; the target Mac has no Owner to substitute.
#[test]
fn remote_person_create_records_the_signed_in_person_as_creator_and_approver() {
    let endpoint = sample_endpoint();
    let person_id: PersonId = "019c0000-0000-7000-8000-0000000009a1"
        .parse()
        .expect("person id");
    let request = sample_execute_request(RemoteCreateCreator::Person {
        person_id: person_id.clone(),
    });
    let expected = ProviderIdentity::try_human(format!("central-person:{}", person_id.as_str()))
        .expect("person attribution");

    let built = build_local_create_request(&endpoint, &request).expect("person create builds");
    assert_eq!(built.created_by, expected);
    assert_eq!(built.approver, expected);
}

#[test]
fn remote_parent_create_uses_central_parent_attribution() {
    let endpoint = sample_endpoint();
    let parent_id = CentralSessionId::try_from("019c0000-0000-7000-8000-000000000999".to_owned())
        .expect("central session id");
    let request = sample_execute_request(RemoteCreateCreator::ParentSession {
        parent_central_session_id: parent_id.clone(),
    });
    let expected = ProviderIdentity::try_human(format!("central-parent:{}", parent_id.as_str()))
        .expect("parent attribution");

    let built = build_local_create_request(&endpoint, &request).expect("parent create builds");
    assert_eq!(built.created_by, expected);
    assert_eq!(built.approver, expected);
}
