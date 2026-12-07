use std::ffi::OsString;

use central_person_link_client::{
    machines::{MachineAllowanceState, OrganizationMachineStateFilter},
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use serde_json::Value;

use super::*;
use crate::central_command::{CentralCommand, real_central_fixture_test::RealCentralFixture};

const UNKNOWN_MACHINE: &str = "019f0000-0000-7000-8000-00000000cf0f";

fn parse(arguments: &[&str]) -> Result<CentralCommand, CentralCommandError> {
    CentralCommand::parse(arguments.iter().copied().map(OsString::from).collect())
}

fn parse_list(extra: &[&str]) -> MachinesListArguments {
    let arguments: Vec<&str> = ["machines", "--target", "fleet.json"]
        .into_iter()
        .chain(extra.iter().copied())
        .collect();
    match parse(&arguments).unwrap() {
        CentralCommand::Machines(arguments) => arguments,
        other => panic!("expected machines command, got {other:?}"),
    }
}

fn parse_allowance(
    action: &str,
    machine: &str,
    workspace: &str,
    extra: &[&str],
) -> MachineAllowanceArguments {
    let arguments: Vec<&str> = [
        "machine",
        action,
        "--target",
        "fleet.json",
        "--machine-id",
        machine,
        "--workspace-id",
        workspace,
    ]
    .into_iter()
    .chain(extra.iter().copied())
    .collect();
    match parse(&arguments).unwrap() {
        CentralCommand::Machine(arguments) => arguments,
        other => panic!("expected machine command, got {other:?}"),
    }
}

fn manager(person: &mut collaboration_central_conformance::signin_fixtures::Person) {
    person.permissions.extend(
        [
            "workspaceAdmin:allowMachine",
            "workspaceAdmin:withdrawMachine",
            // The Owner sees every machine, allowed anywhere or nowhere (DA-R1).
            "workspace:discover",
        ]
        .map(str::to_owned),
    );
}

#[test]
fn machines_defaults_to_every_state_and_accepts_each_filter() {
    assert_eq!(parse_list(&[]).state, OrganizationMachineStateFilter::All);
    assert!(!parse_list(&[]).json);
    for (value, filter) in [
        ("active", OrganizationMachineStateFilter::Active),
        ("revoked", OrganizationMachineStateFilter::Revoked),
        ("all", OrganizationMachineStateFilter::All),
    ] {
        assert_eq!(parse_list(&["--state", value, "--json"]).state, filter);
    }
    let refused = parse(&["machines", "--target", "fleet.json", "--state", "enrolled"]);
    assert!(
        matches!(&refused, Err(CentralCommandError::Arguments(message)) if message.contains("use active, revoked or all")),
        "{refused:?}"
    );
}

#[test]
fn allow_and_revoke_workspace_name_the_target_state_and_require_both_ids() {
    let workspace = "019f0000-0000-7000-8000-00000000cf01";
    let allow = parse_allowance(
        "allow-workspace",
        MACHINE_LINK_FIXTURE_MACHINE,
        workspace,
        &[],
    );
    assert_eq!(allow.state, MachineAllowanceState::Active);
    assert_eq!(
        allow.target.machine_id.as_str(),
        MACHINE_LINK_FIXTURE_MACHINE
    );
    assert_eq!(allow.target.workspace_id.as_str(), workspace);
    let revoke = parse_allowance(
        "revoke-workspace",
        MACHINE_LINK_FIXTURE_MACHINE,
        workspace,
        &["--json"],
    );
    assert_eq!(revoke.state, MachineAllowanceState::Withdrawn);
    assert!(revoke.target.json);
    for missing in [
        vec![
            "machine",
            "allow-workspace",
            "--target",
            "f",
            "--workspace-id",
            workspace,
        ],
        vec![
            "machine",
            "allow-workspace",
            "--target",
            "f",
            "--machine-id",
            MACHINE_LINK_FIXTURE_MACHINE,
        ],
        vec![
            "machine",
            "allow-workspace",
            "--target",
            "f",
            "--machine-id",
            "not-an-id",
            "--workspace-id",
            workspace,
        ],
    ] {
        assert!(
            matches!(parse(&missing), Err(CentralCommandError::Arguments(_))),
            "{missing:?}"
        );
    }
}

#[tokio::test]
async fn machines_list_and_workspace_allowance_round_trip_on_real_central() {
    let fixture = RealCentralFixture::start(manager).await;
    let mut client = fixture.client();

    // Arrange: the fixture machine is enrolled with no workspaces.
    let mut listed = Vec::new();
    list(&parse_list(&[]), &mut client, &mut listed)
        .await
        .unwrap();
    let text = String::from_utf8(listed).unwrap();
    assert!(
        text.contains(&format!("Machine ID: {MACHINE_LINK_FIXTURE_MACHINE}\n"))
            && text.contains("Label: Link test machine\n")
            && text.contains("State: active\n")
            && text.contains("Presence: unknown\n")
            && text.contains("Workspaces: none\n"),
        "{text}"
    );
    let CreateOrganizationWorkspaceResult::Created { workspace } = client
        .create_workspace(
            WorkspaceCreateName::try_from("Engineering".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap()
    else {
        panic!("the fixture workspace was not created");
    };
    let workspace_id = workspace.workspace_id.to_string();

    // Act: allow the machine into the workspace.
    let mut allowed = Vec::new();
    let status = set_allowance(
        &parse_allowance(
            "allow-workspace",
            MACHINE_LINK_FIXTURE_MACHINE,
            &workspace_id,
            &[],
        ),
        &mut client,
        &mut allowed,
    )
    .await
    .unwrap();

    // Assert: the answer, then the list, show the allowance.
    assert_eq!(status, MachineAllowanceExit::Applied);
    assert_eq!(
        String::from_utf8(allowed).unwrap(),
        format!(
            "Machine {MACHINE_LINK_FIXTURE_MACHINE} may use workspace Engineering ({workspace_id}).\n"
        )
    );
    let mut listed_json = Vec::new();
    list(
        &parse_list(&["--json", "--state", "active"]),
        &mut client,
        &mut listed_json,
    )
    .await
    .unwrap();
    let page: Value = serde_json::from_slice(&listed_json).unwrap();
    assert_eq!(
        page["machines"][0]["allowedWorkspaces"],
        serde_json::json!([{
            "workspaceId": workspace_id, "workspaceName": "Engineering", "state": "active",
            "updatedAtMillis": page["machines"][0]["allowedWorkspaces"][0]["updatedAtMillis"],
        }]),
        "{page}"
    );

    // Act: take the workspace away, as JSON.
    let mut revoked = Vec::new();
    let status = set_allowance(
        &parse_allowance(
            "revoke-workspace",
            MACHINE_LINK_FIXTURE_MACHINE,
            &workspace_id,
            &["--json"],
        ),
        &mut client,
        &mut revoked,
    )
    .await
    .unwrap();

    // Assert
    assert_eq!(status, MachineAllowanceExit::Applied);
    let answer: Value = serde_json::from_slice(&revoked).unwrap();
    assert_eq!(answer["result"], "applied", "{answer}");
    assert_eq!(answer["allowance"]["state"], "withdrawn", "{answer}");
    let mut after = Vec::new();
    list(&parse_list(&[]), &mut client, &mut after)
        .await
        .unwrap();
    assert!(
        String::from_utf8(after)
            .unwrap()
            .contains("Workspaces: none\n")
    );
    let mut none_revoked = Vec::new();
    list(
        &parse_list(&["--state", "revoked"]),
        &mut client,
        &mut none_revoked,
    )
    .await
    .unwrap();
    assert_eq!(String::from_utf8(none_revoked).unwrap(), "No machines.\n");

    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn machine_allowance_refusals_print_their_reason_and_return_the_refused_exit() {
    let fixture = RealCentralFixture::start(manager).await;
    let mut client = fixture.client();
    let unknown_workspace = "019f0000-0000-7000-8000-00000000cf01";
    // Letting a machine in needs the workspace's management (D8): the person
    // manages the workspace they create.
    let CreateOrganizationWorkspaceResult::Created { workspace: managed } = client
        .create_workspace(
            WorkspaceCreateName::try_from("Managed".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap()
    else {
        panic!("the fixture workspace was not created");
    };
    let managed = managed.workspace_id.to_string();

    let mut text = Vec::new();
    let status = set_allowance(
        &parse_allowance("allow-workspace", UNKNOWN_MACHINE, &managed, &[]),
        &mut client,
        &mut text,
    )
    .await
    .unwrap();
    assert_eq!(status, MachineAllowanceExit::Refused);
    assert_eq!(status.code(), 3);
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "Central refused the workspace allowance: no such machine in this organization.\n"
    );

    let mut json = Vec::new();
    let status = set_allowance(
        &parse_allowance(
            "allow-workspace",
            MACHINE_LINK_FIXTURE_MACHINE,
            unknown_workspace,
            &["--json"],
        ),
        &mut client,
        &mut json,
    )
    .await
    .unwrap();
    assert_eq!(status, MachineAllowanceExit::Refused);
    // A workspace the person does not manage, here one that does not exist,
    // is refused before it is looked up (DA-R10).
    assert_eq!(
        serde_json::from_slice::<Value>(&json).unwrap(),
        serde_json::json!({"result":"refused","reason":{"kind":"notPermitted"}})
    );

    drop(client);
    fixture.close().await;
}
