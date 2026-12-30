//! Initiative writes through the compiled CLI and workspace MCP endpoint.
use super::{ITEM, REMOVED_FLAGS, REQUEST, WORKSPACE, assert_command_contract, done, write};
use collaboration_client::central_tool_port::{Description, WorkspaceOperation};
use collaboration_client::switchboard_workspace_ports::workspace_write_tools::{
    ResourceName, WorkStatus,
};
use serde_json::json;

#[tokio::test]
async fn cli_initiative_writes_send_the_name_description_and_status() {
    let name = ResourceName::try_from("Platform".to_owned()).unwrap();
    let description = Description::try_from("Build and test".to_owned()).unwrap();
    let details = ["--name", "Platform", "--description", "Build and test"];
    for (verb, fields, operation) in [
        (
            "create",
            details.to_vec(),
            WorkspaceOperation::CreateInitiative {
                name: name.clone(),
                description: description.clone(),
            },
        ),
        (
            "update",
            [&[ITEM][..], &details].concat(),
            WorkspaceOperation::UpdateInitiative {
                initiative_id: ITEM.parse().unwrap(),
                name,
                description,
            },
        ),
        (
            "set-status",
            vec![ITEM, "--status", "on-hold"],
            WorkspaceOperation::SetInitiativeStatus {
                initiative_id: ITEM.parse().unwrap(),
                status: WorkStatus::OnHold,
            },
        ),
    ] {
        let (answer, text) = done(
            if verb == "create" {
                "created"
            } else {
                "updated"
            },
            "initiative",
            19,
        );
        let command = [
            &[
                "initiative",
                verb,
                "--workspace-id",
                WORKSPACE,
                "--request-id",
                REQUEST,
            ][..],
            &fields,
        ]
        .concat();
        assert_command_contract(&command, &answer, &text, write(operation), REMOVED_FLAGS).await;
    }
}

#[tokio::test]
async fn cli_set_initiative_projects_preserves_order_and_accepts_explicit_clear() {
    let (answer, text) = done("updated", "initiative", 20);
    let first = "019a0000-0000-7000-8000-00000000009f";
    let second = "019a0000-0000-7000-8000-000000000094";
    for ids in [vec![first, second], vec![]] {
        let projects = json!(ids).to_string();
        assert_command_contract(
            &[
                "initiative",
                "set-projects",
                "--workspace-id",
                WORKSPACE,
                ITEM,
                "--project-ids",
                &projects,
                "--request-id",
                REQUEST,
            ],
            &answer,
            &text,
            write(WorkspaceOperation::SetInitiativeProjects {
                initiative_id: ITEM.parse().unwrap(),
                project_ids: ids.iter().map(|id| id.parse().unwrap()).collect(),
            }),
            REMOVED_FLAGS,
        )
        .await;
    }
}
