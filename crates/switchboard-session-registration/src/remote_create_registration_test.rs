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
fn remote_codex_settings_distinguish_person_from_session_starts() {
    use crate::create_admission_policy::check_target_codex_settings;
    let person = RemoteCreateCreator::Person {
        person_id: "019c0000-0000-7000-8000-0000000009a1".parse().unwrap(),
    };
    let session: CentralSessionId = "019c0000-0000-7000-8000-000000000999".parse().unwrap();
    let creators = [
        RemoteCreateCreator::ParentSession {
            parent_central_session_id: session.clone(),
        },
        RemoteCreateCreator::OrdinarySessionCreator {
            creator_central_session_id: session,
        },
    ];
    let mut remote = sample_execute_request(person.clone());
    remote.agent_program = HarnessKind::Codex;
    let mut endpoint = sample_endpoint();
    endpoint.endpoint_id = "codex-local".to_owned().try_into().unwrap();
    let mut request = build_local_create_request(&endpoint, &remote).unwrap();
    for mode in [None, Some("auto"), Some("default"), Some("plan")] {
        for model in [None, Some("gpt-5.6-sol")] {
            for effort in [None, Some("medium")] {
                let settings = request.settings.as_mut().unwrap();
                settings.mode = mode.map(str::to_owned);
                settings.model = model.map(str::to_owned);
                settings.effort = effort.map(str::to_owned);
                check_target_codex_settings(&person, &request).unwrap();
                for creator in &creators {
                    let allowed =
                        matches!(mode, None | Some("auto")) && model.is_some() && effort.is_some();
                    assert_eq!(
                        check_target_codex_settings(creator, &request).is_ok(),
                        allowed,
                        "{creator:?} {mode:?} {model:?} {effort:?}"
                    );
                }
            }
        }
    }
    for (mode, model, effort, fast) in [
        ("unknown", "model", "medium", None),
        ("auto", "", "medium", None),
        ("auto", "bad model", "medium", None),
        ("auto", "model", "", None),
        ("auto", "model", "bad\teffort", None),
        ("auto", "model", "medium", Some("off")),
    ] {
        let settings = request.settings.as_mut().unwrap();
        settings.mode = Some(mode.to_owned());
        settings.model = Some(model.to_owned());
        settings.effort = Some(effort.to_owned());
        settings.fast = fast.map(str::to_owned);
        assert!(check_target_codex_settings(&person, &request).is_err());
    }
    request.settings.as_mut().unwrap().fast = None;
    check_target_codex_settings(&person, &request).unwrap();
    request.work_roots.push(request.working_directory.clone());
    assert!(check_target_codex_settings(&person, &request).is_err());
}
