use std::{ffi::OsString, sync::Arc};

use central_person_link_client::{
    test_support::{
        fixture_authority::{FixturePerson, INITIAL_SECONDS},
        fixture_signin::ApprovalSignIn,
    },
    workspaces::{CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult},
};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use router_clock::ManualClock;
use serde_json::json;

use super::*;
use crate::central_command::{CentralCommand, arguments::WorkspaceCommand};

const PERSON: FixturePerson = FixturePerson {
    organization: ORGANIZATION,
    person: OWNER,
    subject: OWNER_SUBJECT,
    policy: POLICY,
    session: SESSION,
};

struct WorkspaceFixture {
    central: MachineLinkFixture,
    signin: ApprovalSignIn,
}

impl WorkspaceFixture {
    async fn start(configure: impl Fn(&mut Person) + Send + Sync + 'static) -> Self {
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
        ));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        for floor in [
            json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
                "state":"active", "permissionPolicyDigest":POLICY}),
            json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
                .await
                .unwrap();
        }
        let signin = ApprovalSignIn::start(clock, central.origin(), PERSON, move |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            configure(&mut person);
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        })
        .await;
        Self { central, signin }
    }

    async fn close(self) {
        self.signin.close().await;
        self.central.close().await.unwrap();
    }
}

fn parse_workspaces(extra: &[&str]) -> WorkspacesListArguments {
    let args = ["workspaces", "--target", "fleet.json"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(OsString::from)
        .collect();
    match CentralCommand::parse(args).unwrap() {
        CentralCommand::Workspaces(arguments) => arguments,
        other => panic!("expected workspaces command, got {other:?}"),
    }
}

fn parse_create(extra: &[&str]) -> WorkspaceCreateArguments {
    let args = ["workspace", "create", "--target", "fleet.json"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(OsString::from)
        .collect();
    match CentralCommand::parse(args).unwrap() {
        CentralCommand::Workspace(WorkspaceCommand::Create(arguments)) => arguments,
        other => panic!("expected workspace create command, got {other:?}"),
    }
}

#[tokio::test]
async fn workspace_create_renders_text_and_json_and_handles_refusals_on_real_central() {
    let fixture = WorkspaceFixture::start(|_| {}).await;
    let mut client = fixture.signin.client();

    let mut stdout = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering", "--description", "Core engineering"]),
        &mut client,
        &mut stdout,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Created);
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("Created workspace: Engineering\n"), "{text}");
    assert!(text.contains("Workspace ID: "), "{text}");
    assert!(text.contains("State: active\n"), "{text}");
    assert!(text.contains("Description: Core engineering\n"), "{text}");

    let mut json_stdout = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Operations", "--json"]),
        &mut client,
        &mut json_stdout,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Created);
    let created: CreateOrganizationWorkspaceResult = serde_json::from_slice(&json_stdout).unwrap();
    assert!(
        matches!(
            &created,
            CreateOrganizationWorkspaceResult::Created { workspace }
                if workspace.name.as_str() == "Operations" && workspace.description.as_str().is_empty()
        ),
        "{created:?}"
    );

    let mut duplicate_text = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering"]),
        &mut client,
        &mut duplicate_text,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Refused);
    assert_eq!(
        String::from_utf8(duplicate_text).unwrap(),
        "Central refused workspace creation: workspace name is already in use.\n"
    );

    let mut duplicate_json = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering", "--json"]),
        &mut client,
        &mut duplicate_json,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Refused);
    assert_eq!(
        serde_json::from_slice::<CreateOrganizationWorkspaceResult>(&duplicate_json).unwrap(),
        CreateOrganizationWorkspaceResult::Refused {
            reason: CreateOrganizationWorkspaceRefusal::NameInUse {},
        }
    );

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn workspace_create_reports_second_factor_refusal_cleanly() {
    let fixture = WorkspaceFixture::start(|person| {
        person.second_factor_at = None;
    })
    .await;
    let mut client = fixture.signin.client();

    let mut stdout = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "NeedsTwoFactor"]),
        &mut client,
        &mut stdout,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Refused);
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("recent second-factor sign-in required"),
        "{text}"
    );

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn workspaces_list_prints_id_name_state_and_json_on_real_central() {
    let fixture = WorkspaceFixture::start(|_| {}).await;
    let mut client = fixture.signin.client();

    let mut create_out = Vec::new();
    let status = create_with_client(
        &parse_create(&["--name", "Engineering", "--description", "Core engineering"]),
        &mut client,
        &mut create_out,
    )
    .await
    .unwrap();
    assert_eq!(status, WorkspaceCreateExit::Created);

    let mut text_stdout = Vec::new();
    list_with_client(&parse_workspaces(&[]), &mut client, &mut text_stdout)
        .await
        .unwrap();
    let text = String::from_utf8(text_stdout).unwrap();
    assert!(text.contains("Workspace ID: "), "{text}");
    assert!(text.contains("Name: Engineering\n"), "{text}");
    assert!(text.contains("State: active\n"), "{text}");
    assert!(text.contains("Description: Core engineering\n"), "{text}");
    assert!(
        !text.contains("Press Return to refresh"),
        "default workspaces output must exit cleanly without watch prompt: {text}"
    );

    let mut json_stdout = Vec::new();
    list_with_client(
        &parse_workspaces(&["--json"]),
        &mut client,
        &mut json_stdout,
    )
    .await
    .unwrap();
    let payload: serde_json::Value = serde_json::from_slice(&json_stdout).unwrap();
    let workspaces = payload["workspaces"].as_array().unwrap();
    assert!(
        workspaces.iter().any(|entry| {
            entry["name"] == "Engineering"
                && entry["state"] == "active"
                && entry["workspaceId"].as_str().is_some()
        }),
        "{payload}"
    );

    drop(client);
    fixture.close().await;
}
