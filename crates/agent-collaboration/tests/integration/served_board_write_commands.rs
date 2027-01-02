//! Immediate board writes through the real binary over a served socket.
use collaboration_client::central_tool_port::{
    CentralToolPayload, Description, RemovedField, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_client::switchboard_workspace_ports::work_item_write_tools::IssueTitle;
use collaboration_client::switchboard_workspace_ports::workspace_write_tools::{
    ResourceName, WorkStatus,
};
use serde_json::{Value, json};

use super::served_link_commands::{ITEM, WORKSPACE, assert_command_contract};

#[path = "board/served_initiative_writes.rs"]
mod initiative_writes;

const REQUEST: &str = "019a0000-0000-7000-8000-0000000000a9";

const REMOVED_FLAGS: &[(&str, RemovedField)] = &[
    ("--protocol-version", RemovedField::ProtocolVersion),
    ("--acting-for", RemovedField::ActingFor),
];

#[expect(clippy::unwrap_used, reason = "the IDs are literals")]
fn write(operation: WorkspaceOperation) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: Some(REQUEST.parse().unwrap()),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation,
    })
}

/// Central's done answer for a write to `ITEM` of `kind`, and its text.
fn done(change: &str, kind: &str, position: u64) -> (Value, String) {
    let heading = if change == "created" {
        "Created"
    } else {
        "Updated"
    };
    (
        json!({"kind":"done","answer":{"kind":change,"item":{"kind":kind,"id":ITEM},"position":position}}),
        format!("{heading}: {kind} {ITEM}\nChange: {position}"),
    )
}

#[tokio::test]
async fn cli_area_update_sends_the_name_and_an_optional_description() {
    let (answer, text) = done("updated", "area", 8);
    let command = [
        "area",
        "update",
        "--workspace-id",
        WORKSPACE,
        ITEM,
        "--name",
        "Platform",
        "--request-id",
        REQUEST,
    ];
    assert_command_contract(
        &command,
        &answer,
        &text,
        write(WorkspaceOperation::UpdateArea {
            area_id: ITEM.parse().unwrap(),
            name: ResourceName::try_from("Platform".to_owned()).unwrap(),
            description: None,
        }),
        REMOVED_FLAGS,
    )
    .await;
    assert_command_contract(
        &[&command[..], &["--description", "Platform engineering"]].concat(),
        &answer,
        &text,
        write(WorkspaceOperation::UpdateArea {
            area_id: ITEM.parse().unwrap(),
            name: ResourceName::try_from("Platform".to_owned()).unwrap(),
            description: Some(Description::try_from("Platform engineering".to_owned()).unwrap()),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_area_archive_sends_one_archive_of_the_area() {
    let (answer, text) = done("updated", "area", 9);
    assert_command_contract(
        &[
            "area",
            "archive",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::ArchiveArea {
            area_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_project_update_sends_the_title_and_an_optional_description() {
    let (answer, text) = done("updated", "project", 10);
    assert_command_contract(
        &[
            "project",
            "update",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--title",
            "Release 0.3",
            "--description",
            "Next release",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::UpdateProject {
            project_id: ITEM.parse().unwrap(),
            title: ResourceName::try_from("Release 0.3".to_owned()).unwrap(),
            description: Some(Description::try_from("Next release".to_owned()).unwrap()),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_project_set_status_sends_the_status_named_on_the_command_line() {
    let (answer, text) = done("updated", "project", 11);
    assert_command_contract(
        &[
            "project",
            "set-status",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--status",
            "on-hold",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::SetProjectStatus {
            project_id: ITEM.parse().unwrap(),
            status: WorkStatus::OnHold,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_deliverable_create_sends_the_project_and_title() {
    let (answer, text) = done("created", "deliverable", 12);
    assert_command_contract(
        &[
            "deliverable",
            "create",
            "--workspace-id",
            WORKSPACE,
            "--project-id",
            ITEM,
            "--title",
            "Signed builds",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::CreateDeliverable {
            project_id: ITEM.parse().unwrap(),
            title: ResourceName::try_from("Signed builds".to_owned()).unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_issue_create_sends_the_deliverable_and_title() {
    let (answer, text) = done("created", "issue", 13);
    assert_command_contract(
        &[
            "issue",
            "create",
            "--workspace-id",
            WORKSPACE,
            "--deliverable-id",
            ITEM,
            "--title",
            "Notarize the tarball",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::CreateIssue {
            deliverable_id: ITEM.parse().unwrap(),
            title: IssueTitle::try_from("Notarize the tarball".to_owned()).unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_issue_update_sends_the_new_title() {
    let (answer, text) = done("updated", "issue", 14);
    assert_command_contract(
        &[
            "issue",
            "update",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--title",
            "Sign and notarize the tarball",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::UpdateIssue {
            issue_id: ITEM.parse().unwrap(),
            title: IssueTitle::try_from("Sign and notarize the tarball".to_owned()).unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_issue_set_status_sends_the_status_and_prints_an_unchanged_answer() {
    assert_command_contract(
        &[
            "issue",
            "set-status",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--status",
            "closed",
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":"issue","id":ITEM}}}),
        &format!("Unchanged: issue {ITEM} was already in that state"),
        write(WorkspaceOperation::SetIssueStatus {
            issue_id: ITEM.parse().unwrap(),
            status: WorkStatus::Closed,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

/// Runs the binary with no socket behind it: a refusal here comes from argument parsing.
#[expect(clippy::unwrap_used, reason = "the CLI fixture must execute")]
fn run_unserved(arguments: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .env("CLAUDE_CODE_SESSION_ID", "board-reader")
        .output()
        .unwrap()
}

#[test]
fn bad_board_write_arguments_are_usage_errors_before_any_call() {
    let cases: [&[&str]; 9] = [
        &[
            "initiative",
            "set-projects",
            "--workspace-id",
            WORKSPACE,
            ITEM,
        ],
        &[
            "initiative",
            "set-projects",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--project-ids",
            r#"["bad-id"]"#,
        ],
        &[
            "deliverable",
            "update",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--title",
            "",
        ],
        &[
            "deliverable",
            "set-status",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--status",
            "done",
        ],
        &[
            "issue",
            "set-status",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--status",
            "done",
        ],
        &[
            "project",
            "set-status",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--status",
            "onHold",
        ],
        &[
            "area",
            "update",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--name",
            "Platform",
            "--description",
            "   ",
        ],
        &[
            "project",
            "update",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--title",
            "",
        ],
        &[
            "deliverable",
            "create",
            "--workspace-id",
            WORKSPACE,
            "--title",
            "x",
        ],
    ];
    for arguments in cases {
        // Act
        let output = run_unserved(&[arguments, &["--json"]].concat());

        // Assert
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{arguments:?} must answer JSON ({error}): stderr={}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert_eq!(answer["error"]["stage"], "validation", "{answer}");
    }
}

#[test]
fn the_board_groups_list_their_write_commands_and_refuse_unknown_ones() {
    // `project` still has retired leaves, so an unknown verb there is a retired command; the
    // other groups have none and answer with their own usage.
    for (group, verbs, unknown_refusal) in [
        (
            "area",
            &["update", "archive"][..],
            "unrecognized subcommand",
        ),
        (
            "project",
            &["update", "set-status"][..],
            "not available in this build",
        ),
        (
            "deliverable",
            &["create", "update", "set-status"][..],
            "unrecognized subcommand",
        ),
        (
            "initiative",
            &["create", "update", "set-status", "set-projects"][..],
            "unrecognized subcommand",
        ),
        (
            "issue",
            &["create", "update", "set-status"][..],
            "unrecognized subcommand",
        ),
    ] {
        // Act
        let help = run_unserved(&[group, "--help"]);
        let unknown = run_unserved(&[group, "unknown-subcommand"]);

        // Assert
        assert_eq!(help.status.code(), Some(0), "{group} --help");
        let listed = String::from_utf8_lossy(&help.stdout);
        for verb in verbs {
            assert!(
                listed.contains(verb),
                "{group} --help lists {verb}: {listed}"
            );
        }
        assert_eq!(unknown.status.code(), Some(2), "{group} unknown-subcommand");
        let stderr = String::from_utf8_lossy(&unknown.stderr);
        assert!(
            stderr.contains(unknown_refusal)
                && stderr.contains(&format!("agent-collaboration {group}")),
            "{group}: {stderr}"
        );
    }
}

#[test]
fn the_executable_help_lists_every_board_write_command() {
    // Act
    let help = run_unserved(&["--help"]);

    // Assert
    let text = String::from_utf8_lossy(&help.stdout);
    for line in [
        "area update --workspace-id UUID AREA_ID --name TEXT [--description TEXT]",
        "area archive --workspace-id UUID AREA_ID",
        "project update --workspace-id UUID PROJECT_ID --title TEXT [--description TEXT]",
        "project set-status --workspace-id UUID PROJECT_ID --status backlog|open|on-hold|closed",
        "deliverable create --workspace-id UUID --project-id UUID --title TEXT",
        "deliverable update --workspace-id UUID DELIVERABLE_ID --title TEXT",
        "deliverable set-status --workspace-id UUID DELIVERABLE_ID --status backlog|open|on-hold|closed",
        "thread reopen --workspace-id UUID THREAD_ID",
        "initiative create --workspace-id UUID --name TEXT --description TEXT",
        "initiative update --workspace-id UUID INITIATIVE_ID --name TEXT --description TEXT",
        "initiative set-status --workspace-id UUID INITIATIVE_ID --status backlog|open|on-hold|closed",
        "initiative set-projects --workspace-id UUID INITIATIVE_ID --project-ids JSON_ARRAY",
        "issue create --workspace-id UUID --deliverable-id UUID --title TEXT",
        "issue update --workspace-id UUID ISSUE_ID --title TEXT",
        "issue set-status --workspace-id UUID ISSUE_ID --status backlog|open|on-hold|closed",
    ] {
        assert!(text.contains(line), "help lists {line}: {text}");
    }
}

#[tokio::test]
async fn cli_deliverable_edits_send_the_target_title_or_status() {
    let (answer, text) = done("updated", "deliverable", 17);
    for (verb, flag, value, operation) in [
        (
            "update",
            "--title",
            "Release testing",
            WorkspaceOperation::UpdateDeliverable {
                deliverable_id: ITEM.parse().unwrap(),
                title: ResourceName::try_from("Release testing".to_owned()).unwrap(),
            },
        ),
        (
            "set-status",
            "--status",
            "closed",
            WorkspaceOperation::SetDeliverableStatus {
                deliverable_id: ITEM.parse().unwrap(),
                status: WorkStatus::Closed,
            },
        ),
    ] {
        assert_command_contract(
            &[
                "deliverable",
                verb,
                "--workspace-id",
                WORKSPACE,
                ITEM,
                flag,
                value,
                "--request-id",
                REQUEST,
            ],
            &answer,
            &text,
            write(operation),
            REMOVED_FLAGS,
        )
        .await;
    }
}

#[tokio::test]
async fn cli_thread_reopen_targets_the_existing_thread() {
    let (answer, text) = done("updated", "thread", 18);
    assert_command_contract(
        &[
            "thread",
            "reopen",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::ReopenThread {
            thread_id: ITEM.parse().unwrap(),
        }),
        &[
            ("--project-id", RemovedField::ProjectQualifier),
            ("--acting-for", RemovedField::ActingFor),
        ],
    )
    .await;
}
