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

#[tokio::test]
async fn ordinary_starts_keep_the_creator_without_giving_the_starter_approval_authority() {
    use crate::registration_fixture::{
        PARENT_ID, RegistrationFixture, WORKSPACE_ID, create_request, parent,
    };
    use central_link_protocol::{CentralCall, CentralCallReply};
    use fleet_identity_protocol::{SessionStartEligibility, StartAuthority};
    use switchboard_session_store_contracts::{ProviderRegistrationCreator, StoredSessionKind};

    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let mut local = create_request();
    local.session_kind = Some(collaboration_protocol::RequestedSessionKind::Ordinary);
    local.created_by = ProviderIdentity::Session(parent());
    local.approver = local.created_by.clone();
    let admitted = registrar
        .admit_session_start(local, parent(), None)
        .unwrap();
    let (local,local_start)=fixture.drive(registrar.prepare_start(admitted),|call| {
        let CentralCall::CheckSessionStartEligibility(request)=call else {panic!("expected eligibility")};
        assert!(matches!(&request.body.authority,StartAuthority::SessionOrdinary {session_id,..} if session_id.as_str()==PARENT_ID));
        CentralCallReply::CheckSessionStartEligibility(fleet_rpc::Envelope{
            target:request.target.clone(),
            body:SessionStartEligibility::Eligible {workspace_id:WORKSPACE_ID.parse().unwrap(),binding:request.body.binding().unwrap()},
        })
    }).await.unwrap();
    let remote = sample_execute_request(RemoteCreateCreator::OrdinarySessionCreator {
        creator_central_session_id: PARENT_ID.parse().unwrap(),
    });
    let request = build_local_create_request(&sample_endpoint(), &remote).unwrap();
    let execution = crate::provider_start_facts::execution_for_start(&request).unwrap();
    let grant = registrar
        .admit_central_grant_start(
            request,
            remote.grant,
            WORKSPACE_ID.parse().unwrap(),
            None,
            Some(PARENT_ID.parse().unwrap()),
            execution,
        )
        .unwrap();
    let (remote, remote_start) = registrar.prepare_start(grant).await.unwrap();
    let human = ProviderIdentity::try_human(format!("central-session:{PARENT_ID}")).unwrap();
    for request in [local, remote] {
        assert_eq!(request.created_by, human);
        assert_eq!(request.approver, human);
    }
    assert!(!local_start.launch.central_grant_origin);
    assert!(remote_start.launch.central_grant_origin);
    assert!(!local_start.is_central_grant());
    assert!(remote_start.is_central_grant());
    for launch in [local_start.launch, remote_start.launch] {
        assert_eq!(launch.session_kind, StoredSessionKind::Ordinary {});
        assert_eq!(
            launch.creator,
            ProviderRegistrationCreator::Session {
                central_session_id: PARENT_ID.parse().unwrap()
            }
        );
    }
}

#[test]
fn start_execution_defaults_only_missing_modes_across_harnesses() {
    for endpoint in [
        "claude-local",
        "cursor-local",
        "antigravity-local",
        "codex-local",
    ] {
        let mut request = crate::registration_fixture::create_request();
        request.endpoint.endpoint_id = endpoint.to_owned().try_into().unwrap();
        request.settings = None;
        let execution = crate::provider_start_facts::execution_for_start(&request).unwrap();
        assert_eq!(execution.mode.as_str(), "auto");
        for mode in ["", "  "] {
            request.settings = Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some(mode.into()),
                ..Default::default()
            });
            assert!(crate::provider_start_facts::execution_for_start(&request).is_err());
        }
    }
}

#[tokio::test]
async fn remote_create_submits_auto_and_rejects_bypass_before_dispatch() {
    use crate::registration_fixture::{RegistrationFixture, create_request, parent};
    use central_link_protocol::{
        CentralCall, CentralCallReply,
        session_create_rpc::{CreateRemoteSessionRefusal, CreateRemoteSessionReply},
    };
    use collaboration_protocol::{ConversationOperationFailureKind, ProviderRequestedSettings};

    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let caller = parent();
    for (endpoint, program) in [
        ("claude-local", HarnessKind::Claude),
        ("cursor-local", HarnessKind::Cursor),
        ("antigravity-local", HarnessKind::Antigravity),
        ("codex-local", HarnessKind::Codex),
    ] {
        for mode in [
            None,
            Some(""),
            Some("  "),
            Some("bypassPermissions"),
            Some("danger-full-access"),
        ] {
            let mut request = create_request();
            request.operation_id = collaboration_protocol::OperationId::generate();
            request.endpoint.endpoint_id = endpoint.to_owned().try_into().unwrap();
            request.created_by = ProviderIdentity::Session(caller.clone());
            request.approver = request.created_by.clone();
            request.target_machine_id = Some("019abcde-f001-7a23-8b45-6789abcdef29".into());
            request.settings = Some(ProviderRequestedSettings {
                mode: mode.map(str::to_owned),
                model: Some("fixture".into()),
                effort: Some("high".into()),
                fast: None,
            });
            let action = registrar.submit_remote_create_from_session(
                &request,
                &caller,
                None,
                crate::CALL_BUDGET,
            );
            let mut sent = 0;
            let refusal = fixture
                .drive(action, |call| {
                    let CentralCall::CreateSession(envelope) = call else {
                        panic!("expected create")
                    };
                    sent += 1;
                    assert!(mode.is_none());
                    assert_eq!(envelope.body.agent_program, program);
                    assert_eq!(envelope.body.mode, "auto");
                    assert_eq!(envelope.body.access, RemoteSessionAccess::WriteRestricted);
                    CentralCallReply::CreateSession(fleet_rpc::Envelope {
                        target: envelope.target.clone(),
                        body: CreateRemoteSessionReply::Refused {
                            reason: CreateRemoteSessionRefusal::WorkspaceRequired {},
                        },
                    })
                })
                .await
                .unwrap_err();
            assert_eq!(
                sent,
                usize::from(mode.is_none()),
                "{endpoint} {mode:?}: {refusal:?}"
            );
            let expected = if mode.is_none() {
                ConversationOperationFailureKind::InvalidRequest
            } else {
                ConversationOperationFailureKind::AuthenticationRequired
            };
            assert_eq!(refusal.kind, expected);
        }
    }
}
