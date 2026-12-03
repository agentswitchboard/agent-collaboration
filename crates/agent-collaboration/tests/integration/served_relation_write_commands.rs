//! `role project-grant|project-release|deliverable-grant|deliverable-release`,
//! `dependency add|remove`, `backlog add|update|remove|close` and
//! `reference add|remove|link-add|link-remove`: the board's relation writes, through the real
//! compiled binary over a served socket.
use collaboration_client::central_tool_port::{
    CentralToolPayload, Description, ItemRef, RemovedField, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_client::switchboard_workspace_ports::backlog_write_tools::{
    ReferenceTarget, ResourceName,
};
use collaboration_client::switchboard_workspace_ports::reference_write_tools::ReferenceSource;
use collaboration_client::switchboard_workspace_ports::role_write_tools::{
    ActorRef, DeliverableRole, ProjectRole,
};
use serde_json::{Value, json};

use super::served_link_commands::{ITEM, WORKSPACE, assert_command_contract};

const OTHER: &str = "019a0000-0000-7000-8000-0000000000b1";
const REQUEST: &str = "019a0000-0000-7000-8000-0000000000b9";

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

fn done(change: &str, kind: &str, id: &str, position: u64) -> (Value, String) {
    let heading = match change {
        "created" => "Created",
        "removed" => "Removed",
        _ => "Updated",
    };
    (
        json!({"kind":"done","answer":{"kind":change,"item":{"kind":kind,"id":id},"position":position}}),
        format!("{heading}: {kind} {id}\nChange: {position}"),
    )
}

#[tokio::test]
async fn cli_role_project_grant_sends_project_role_and_holder() {
    let (answer, text) = done("updated", "project", ITEM, 8);
    assert_command_contract(
        &[
            "role",
            "project-grant",
            "--workspace-id",
            WORKSPACE,
            "--project-id",
            ITEM,
            "--role",
            "advisor",
            "--holder",
            r#"{"kind":"me"}"#,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::GrantProjectRole {
            project_id: ITEM.parse().unwrap(),
            role: ProjectRole::Advisor,
            holder: ActorRef::Me,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_role_project_release_sends_project_and_role() {
    assert_command_contract(
        &[
            "role",
            "project-release",
            "--workspace-id",
            WORKSPACE,
            "--project-id",
            ITEM,
            "--role",
            "advisor",
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":"project","id":ITEM}}}),
        &format!("Unchanged: project {ITEM} was already in that state"),
        write(WorkspaceOperation::ReleaseProjectRole {
            project_id: ITEM.parse().unwrap(),
            role: ProjectRole::Advisor,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_role_deliverable_grant_sends_deliverable_role_and_holder() {
    let (answer, text) = done("updated", "deliverable", ITEM, 9);
    assert_command_contract(
        &[
            "role",
            "deliverable-grant",
            "--workspace-id",
            WORKSPACE,
            "--deliverable-id",
            ITEM,
            "--role",
            "implementer",
            "--holder",
            r#"{"kind":"me"}"#,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::GrantDeliverableRole {
            deliverable_id: ITEM.parse().unwrap(),
            role: DeliverableRole::Implementer,
            holder: ActorRef::Me,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_role_deliverable_release_sends_deliverable_and_role() {
    let (answer, text) = done("updated", "deliverable", ITEM, 10);
    assert_command_contract(
        &[
            "role",
            "deliverable-release",
            "--workspace-id",
            WORKSPACE,
            "--deliverable-id",
            ITEM,
            "--role",
            "verifier",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::ReleaseDeliverableRole {
            deliverable_id: ITEM.parse().unwrap(),
            role: DeliverableRole::Verifier,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_dependency_add_sends_blocking_and_blocked() {
    let (answer, text) = done("updated", "deliverable", OTHER, 11);
    assert_command_contract(
        &[
            "dependency",
            "add",
            "--workspace-id",
            WORKSPACE,
            "--blocking",
            ITEM,
            "--blocked",
            OTHER,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::AddDependency {
            blocking: ITEM.parse().unwrap(),
            blocked: OTHER.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_dependency_remove_sends_dependency_id() {
    let (answer, text) = done("updated", "deliverable", OTHER, 12);
    assert_command_contract(
        &[
            "dependency",
            "remove",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::RemoveDependency {
            dependency_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_backlog_add_sends_area_title_and_description() {
    let (answer, text) = done("created", "backlogItem", ITEM, 13);
    assert_command_contract(
        &[
            "backlog",
            "add",
            "--workspace-id",
            WORKSPACE,
            "--area-id",
            OTHER,
            "--title",
            "Audit logging",
            "--description",
            "Capture structured audit trails",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::AddBacklogItem {
            area_id: OTHER.parse().unwrap(),
            title: ResourceName::try_from("Audit logging".to_owned()).unwrap(),
            description: Description::try_from("Capture structured audit trails".to_owned())
                .unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_backlog_update_sends_item_title_and_description() {
    let (answer, text) = done("updated", "backlogItem", ITEM, 14);
    assert_command_contract(
        &[
            "backlog",
            "update",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--title",
            "Audit logging v2",
            "--description",
            "Capture correlated trails",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::UpdateBacklogItem {
            item_id: ITEM.parse().unwrap(),
            title: ResourceName::try_from("Audit logging v2".to_owned()).unwrap(),
            description: Description::try_from("Capture correlated trails".to_owned()).unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_backlog_remove_sends_item_id() {
    let (answer, text) = done("removed", "backlogItem", ITEM, 15);
    assert_command_contract(
        &[
            "backlog",
            "remove",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::RemoveBacklogItem {
            item_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_backlog_close_sends_note_and_optional_link() {
    let (answer, text) = done("updated", "backlogItem", ITEM, 16);
    let link_json = format!(r#"{{"kind":"project","id":"{OTHER}"}}"#);
    assert_command_contract(
        &[
            "backlog",
            "close",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--note",
            "Tracked as project",
            "--link",
            &link_json,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::CloseBacklogItem {
            item_id: ITEM.parse().unwrap(),
            note: Description::try_from("Tracked as project".to_owned()).unwrap(),
            link: Some(ItemRef::Project(OTHER.parse().unwrap())),
        }),
        REMOVED_FLAGS,
    )
    .await;
    assert_command_contract(
        &[
            "backlog",
            "close",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--note",
            "No longer needed",
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::CloseBacklogItem {
            item_id: ITEM.parse().unwrap(),
            note: Description::try_from("No longer needed".to_owned()).unwrap(),
            link: None,
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_add_sends_source_target_and_details() {
    let (answer, text) = done("created", "reference", ITEM, 17);
    let source_json = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    let target_json = format!(r#"{{"kind":"project","id":"{OTHER}"}}"#);
    let target = ReferenceTarget::try_from(ItemRef::Project(OTHER.parse().unwrap())).unwrap();
    assert_command_contract(
        &[
            "reference",
            "add",
            "--workspace-id",
            WORKSPACE,
            "--source",
            &source_json,
            "--target",
            &target_json,
            "--details",
            r#"{"relation":"implements"}"#,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::AddReference {
            source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
            target,
            details: Some(json!({"relation":"implements"})),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_remove_sends_reference_id() {
    let (answer, text) = done("removed", "reference", ITEM, 18);
    assert_command_contract(
        &[
            "reference",
            "remove",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::RemoveReference {
            reference_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_link_add_sends_source_url_title_and_details() {
    let (answer, text) = done("created", "link", ITEM, 19);
    let source_json = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    assert_command_contract(
        &[
            "reference",
            "link-add",
            "--workspace-id",
            WORKSPACE,
            "--source",
            &source_json,
            "--url",
            "https://example.invalid/spec",
            "--title",
            "Spec",
            "--details",
            r#"{"section":"3"}"#,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::AddLink {
            source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
            url: "https://example.invalid/spec".to_owned(),
            title: "Spec".to_owned(),
            details: Some(json!({"section":"3"})),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_link_remove_sends_link_id() {
    let (answer, text) = done("removed", "link", ITEM, 20);
    assert_command_contract(
        &[
            "reference",
            "link-remove",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::RemoveLink {
            link_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_add_forwards_negative_numeric_details_and_refuses_missing_details_value() {
    let source = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    let target = format!(r#"{{"kind":"project","id":"{OTHER}"}}"#);
    let (answer, text) = done("created", "reference", ITEM, 22);
    for (raw_details, expected_details) in [
        ("-1", json!(-1)),
        ("-0.25", json!(-0.25)),
        ("-1e-3", json!(-1e-3)),
        ("-1E+3", json!(-1E+3)),
    ] {
        assert_command_contract(
            &[
                "reference",
                "add",
                "--workspace-id",
                WORKSPACE,
                "--source",
                &source,
                "--target",
                &target,
                "--details",
                raw_details,
                "--request-id",
                REQUEST,
            ],
            &answer,
            &text,
            write(WorkspaceOperation::AddReference {
                source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
                target: ReferenceTarget::try_from(ItemRef::Project(OTHER.parse().unwrap()))
                    .unwrap(),
                details: Some(expected_details),
            }),
            REMOVED_FLAGS,
        )
        .await;
    }

    let flag_as_details = run_isolated_validation(&[
        "reference",
        "add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--target",
        &target,
        "--details",
        "--request-id",
        REQUEST,
        "--json",
    ]);
    assert_eq!(flag_as_details.status.code(), Some(2));
    let flag_answer: Value = serde_json::from_slice(&flag_as_details.stdout).unwrap();
    assert_eq!(flag_answer["error"]["stage"], "validation", "{flag_answer}");

    let trailing_details = run_isolated_validation(&[
        "reference",
        "add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--target",
        &target,
        "--json",
        "--details",
    ]);
    assert_eq!(trailing_details.status.code(), Some(2));
    let trailing_answer: Value = serde_json::from_slice(&trailing_details.stdout).unwrap();
    assert_eq!(
        trailing_answer["error"]["stage"], "validation",
        "{trailing_answer}"
    );
    assert!(
        trailing_answer["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("a value is required"),
        "{trailing_answer}"
    );
}

#[tokio::test]
async fn cli_reference_link_add_forwards_negative_numeric_details_and_refuses_missing_details_value()
 {
    let source = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    let (answer, text) = done("created", "link", ITEM, 23);
    for (raw_details, expected_details) in [
        ("-1", json!(-1)),
        ("-0.25", json!(-0.25)),
        ("-1e-3", json!(-1e-3)),
        ("-1E+3", json!(-1E+3)),
    ] {
        assert_command_contract(
            &[
                "reference",
                "link-add",
                "--workspace-id",
                WORKSPACE,
                "--source",
                &source,
                "--url",
                "https://example.invalid/spec",
                "--title",
                "Spec",
                "--details",
                raw_details,
                "--request-id",
                REQUEST,
            ],
            &answer,
            &text,
            write(WorkspaceOperation::AddLink {
                source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
                url: "https://example.invalid/spec".to_owned(),
                title: "Spec".to_owned(),
                details: Some(expected_details),
            }),
            REMOVED_FLAGS,
        )
        .await;
    }

    let flag_as_details = run_isolated_validation(&[
        "reference",
        "link-add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--url",
        "https://example.invalid/spec",
        "--title",
        "Spec",
        "--details",
        "--request-id",
        REQUEST,
        "--json",
    ]);
    assert_eq!(flag_as_details.status.code(), Some(2));
    let flag_answer: Value = serde_json::from_slice(&flag_as_details.stdout).unwrap();
    assert_eq!(flag_answer["error"]["stage"], "validation", "{flag_answer}");

    let trailing_details = run_isolated_validation(&[
        "reference",
        "link-add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--url",
        "https://example.invalid/spec",
        "--title",
        "Spec",
        "--json",
        "--details",
    ]);
    assert_eq!(trailing_details.status.code(), Some(2));
    let trailing_answer: Value = serde_json::from_slice(&trailing_details.stdout).unwrap();
    assert_eq!(
        trailing_answer["error"]["stage"], "validation",
        "{trailing_answer}"
    );
    assert!(
        trailing_answer["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("a value is required"),
        "{trailing_answer}"
    );
}

#[expect(clippy::unwrap_used, reason = "the CLI fixture must execute")]
fn run_unserved(arguments: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .output()
        .unwrap()
}

/// Runs a parser-refusal probe fully isolated from ambient harness sessions and any shared
/// Router service directory. Places `--service-directory` immediately after `group` and `verb`
/// (index 2) so carried-verb dispatch (including `role project-grant` / `role deliverable-*`)
/// is preserved while trailing missing-value probes (such as a final `--details`) stay at the
/// end of `argv`.
#[expect(clippy::unwrap_used, reason = "the CLI fixture must execute")]
fn run_isolated_validation(arguments: &[&str]) -> std::process::Output {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        arguments.len() >= 2,
        "validation probe requires group and verb: {arguments:?}"
    );
    let (prefix, rest) = arguments.split_at(2);
    std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(prefix)
        .arg("--service-directory")
        .arg(directory.path())
        .args(rest)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .output()
        .unwrap()
}

#[test]
fn bad_relation_write_arguments_are_usage_errors_before_any_call() {
    let disallowed_link = format!(r#"{{"kind":"reference","id":"{OTHER}"}}"#);
    let disallowed_source = format!(r#"{{"kind":"area","id":"{OTHER}"}}"#);
    let valid_target = format!(r#"{{"kind":"project","id":"{OTHER}"}}"#);
    let cases: [(&[&str], &[&str]); 6] = [
        (
            &[
                "role",
                "project-grant",
                "--workspace-id",
                WORKSPACE,
                "--project-id",
                ITEM,
                "--role",
                "implementer",
                "--holder",
                r#"{"kind":"me"}"#,
            ],
            &["--role", "implementer"],
        ),
        (
            &[
                "role",
                "deliverable-release",
                "--workspace-id",
                WORKSPACE,
                "--deliverable-id",
                ITEM,
                "--role",
                "lead",
            ],
            &["--role", "lead"],
        ),
        (
            &[
                "backlog",
                "add",
                "--workspace-id",
                WORKSPACE,
                "--area-id",
                ITEM,
                "--title",
                "Work",
                "--description",
                "   ",
            ],
            &["--description"],
        ),
        (
            &[
                "backlog",
                "close",
                "--workspace-id",
                WORKSPACE,
                ITEM,
                "--note",
                "   ",
            ],
            &["--note"],
        ),
        (
            &[
                "backlog",
                "close",
                "--workspace-id",
                WORKSPACE,
                ITEM,
                "--note",
                "Done",
                "--link",
                &disallowed_link,
            ],
            &["--link"],
        ),
        (
            &[
                "reference",
                "add",
                "--workspace-id",
                WORKSPACE,
                "--source",
                &disallowed_source,
                "--target",
                &valid_target,
            ],
            &["--source"],
        ),
    ];
    for (arguments, expected_terms) in cases {
        let output = run_isolated_validation(&[arguments, &["--json"]].concat());
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{arguments:?} must answer JSON ({error}): stderr={}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert_eq!(answer["error"]["stage"], "validation", "{answer}");
        assert_eq!(answer["error"]["kind"], "invalidField", "{answer}");
        let message = answer["error"]["message"].as_str().unwrap_or_default();
        assert!(
            !message.contains("not available in this build"),
            "{arguments:?} fell through to retired-command refusal: {answer}"
        );
        for term in expected_terms {
            assert!(
                message.contains(term),
                "{arguments:?} validation error must mention `{term}`: {answer}"
            );
        }
    }
}

#[test]
fn retired_role_subcommands_stay_refused_while_carried_relation_groups_list_their_verbs() {
    for retired in ["list", "show", "grant", "release"] {
        let output = run_unserved(&["role", retired]);
        assert_eq!(output.status.code(), Some(2), "role {retired}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("not available in this build")
                && stderr.contains("agent-collaboration role"),
            "role {retired}: {stderr}"
        );
    }
    for (group, verbs, unknown_refusal) in [
        (
            "role",
            &[
                "project-grant",
                "project-release",
                "deliverable-grant",
                "deliverable-release",
            ][..],
            "not available in this build",
        ),
        (
            "dependency",
            &["add", "remove"][..],
            "unrecognized subcommand",
        ),
        (
            "backlog",
            &["add", "update", "remove", "close"][..],
            "unrecognized subcommand",
        ),
        (
            "reference",
            &["add", "remove", "link-add", "link-remove"][..],
            "unrecognized subcommand",
        ),
    ] {
        let help = run_unserved(&[group, "--help"]);
        let unknown = run_unserved(&[group, "unknown-subcommand"]);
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
fn the_executable_help_lists_every_relation_write_command() {
    let help = run_unserved(&["--help"]);
    let text = String::from_utf8_lossy(&help.stdout);
    for line in [
        "role project-grant --workspace-id UUID --project-id UUID --role lead|advisor --holder JSON",
        "role project-release --workspace-id UUID --project-id UUID --role lead|advisor",
        "role deliverable-grant --workspace-id UUID --deliverable-id UUID --role implementer|verifier|reviewer --holder JSON",
        "role deliverable-release --workspace-id UUID --deliverable-id UUID --role implementer|verifier|reviewer",
        "dependency add --workspace-id UUID --blocking UUID --blocked UUID",
        "dependency remove --workspace-id UUID DEPENDENCY_ID",
        "backlog add --workspace-id UUID --area-id UUID --title TEXT --description TEXT",
        "backlog update --workspace-id UUID ITEM_ID --title TEXT --description TEXT",
        "backlog remove --workspace-id UUID ITEM_ID",
        "backlog close --workspace-id UUID ITEM_ID --note TEXT [--link JSON]",
        "reference add --workspace-id UUID --source JSON --target JSON [--details JSON]",
        "reference remove --workspace-id UUID REFERENCE_ID",
        "reference link-add --workspace-id UUID --source JSON --url URL --title TEXT [--details JSON]",
        "reference link-remove --workspace-id UUID LINK_ID",
    ] {
        assert!(text.contains(line), "help lists {line}: {text}");
    }
}
