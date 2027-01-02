//! `thread create`, `thread join` and `area list`: the board loop's first steps, through the
//! real binary over a served socket.
use collaboration_client::central_tool_port::{
    CentralToolPayload, ListQuery, RemovedField, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_client::switchboard_workspace_ports::thread_write_tools::{
    MemberRole, PostText, ResourceName,
};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    ListCursor, ListOrder, PageLimit,
};
use serde_json::json;

use super::served_link_commands::{ITEM, WORKSPACE, assert_command_contract};

const AREA: &str = "019a0000-0000-7000-8000-000000000098";
const REQUEST: &str = "019a0000-0000-7000-8000-000000000099";

const WRITE_REMOVED_FLAGS: &[(&str, RemovedField)] = &[
    ("--protocol-version", RemovedField::ProtocolVersion),
    ("--project-id", RemovedField::ProjectQualifier),
    ("--project", RemovedField::ProjectQualifier),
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

#[tokio::test]
async fn cli_thread_create_sends_the_area_title_and_first_post_under_the_given_request_id() {
    assert_command_contract(
        &[
            "thread",
            "create",
            "--workspace-id",
            WORKSPACE,
            "--area-id",
            AREA,
            "--title",
            "Release 0.2",
            "--body",
            "Opening the thread",
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"thread","id":ITEM},"position":4}}),
        &format!("Created: thread {ITEM}\nChange: 4"),
        write(WorkspaceOperation::CreateThread {
            area_id: AREA.parse().unwrap(),
            title: ResourceName::try_from("Release 0.2".to_owned()).unwrap(),
            body: PostText::try_from("Opening the thread".to_owned()).unwrap(),
            addressees: vec![],
        }),
        WRITE_REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_thread_join_sends_the_chosen_role_under_the_given_request_id() {
    assert_command_contract(
        &[
            "thread",
            "join",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--role",
            "observer",
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"updated",
            "item":{"kind":"thread","id":ITEM},"position":6}}),
        &format!("Updated: thread {ITEM}\nChange: 6"),
        write(WorkspaceOperation::JoinThread {
            thread_id: ITEM.parse().unwrap(),
            role: MemberRole::Observer,
        }),
        WRITE_REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_area_create_sends_name_and_description_under_the_given_request_id() {
    use collaboration_client::central_tool_port::Description;

    assert_command_contract(
        &[
            "area",
            "create",
            "--workspace-id",
            WORKSPACE,
            "--name",
            "Releases",
            "--description",
            "Release coordination",
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"area","id":AREA},"position":4}}),
        &format!("Created: area {AREA}\nChange: 4"),
        write(WorkspaceOperation::CreateArea {
            name: ResourceName::try_from("Releases".to_owned()).unwrap(),
            description: Description::try_from("Release coordination".to_owned()).unwrap(),
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--acting-for", RemovedField::ActingFor),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_project_create_sends_area_title_description_and_optional_lead_under_the_given_request_id()
 {
    use collaboration_client::central_tool_port::{ActorRef, Description};

    assert_command_contract(
        &[
            "project",
            "create",
            "--workspace-id",
            WORKSPACE,
            "--area-id",
            AREA,
            "--title",
            "Release 0.2",
            "--description",
            "Release milestone",
            "--lead",
            r#"{"kind":"me"}"#,
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"project","id":ITEM},"position":5}}),
        &format!("Created: project {ITEM}\nChange: 5"),
        write(WorkspaceOperation::CreateProject {
            area_id: AREA.parse().unwrap(),
            title: ResourceName::try_from("Release 0.2".to_owned()).unwrap(),
            description: Description::try_from("Release milestone".to_owned()).unwrap(),
            lead: Some(ActorRef::Me),
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--acting-for", RemovedField::ActingFor),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_area_list_sends_one_list_of_the_workspace_s_areas() {
    assert_command_contract(
        &[
            "area",
            "list",
            "--workspace-id",
            WORKSPACE,
            "--include-archived",
            "--order",
            "oldest-first",
            "--limit",
            "20",
        ],
        &json!({"kind":"done","answer":{"kind":"page","items":[{"kind":"area","item":{
            "areaId":AREA,"workspaceId":WORKSPACE,"name":"Releases",
            "description":"Release coordination","state":"open"}}],"nextCursor":null}}),
        &format!(
            "Items on this page: 1\n\nArea: Releases\nState: open\nArea ID: {AREA}\nDescription: Release coordination\n\nNo more items"
        ),
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            operation: WorkspaceOperation::List {
                query: ListQuery::Areas {
                    include_archived: true,
                },
                cursor: ListCursor::start(ListOrder::OldestFirst),
                limit: PageLimit::try_from(20).unwrap(),
            },
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_project_list_sends_one_list_of_the_area_s_projects() {
    assert_command_contract(
        &[
            "project",
            "list",
            "--workspace-id",
            WORKSPACE,
            "--area-id", AREA,
            "--order",
            "oldest-first",
            "--limit",
            "20",
        ],
        &json!({"kind":"done","answer":{"kind":"page","items":[{"kind":"project","item":{
            "projectId":ITEM,"areaId":AREA,"title":"Release 0.2","description":"Ship it",
            "status":"open","lead":REQUEST}}],"nextCursor":null}}),
        &format!(
            "Items on this page: 1\n\nProject: Release 0.2\nStatus: open\nProject ID: {ITEM}\nArea ID: {AREA}\nLead: {REQUEST}\nDescription: Ship it\n\nNo more items"
        ),
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            operation: WorkspaceOperation::List {
                query: ListQuery::Projects {
                    area_id: AREA.parse().unwrap(),
                },
                cursor: ListCursor::start(ListOrder::OldestFirst),
                limit: PageLimit::try_from(20).unwrap(),
            },
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_work_trail_add_sends_the_category_tags_supersede_and_deliverable() {
    use collaboration_client::switchboard_workspace_ports::work_trail_write_tools::{
        TrailTag, TrailText, WorkLogCategory,
    };
    assert_command_contract(
        &[
            "work-trail",
            "add",
            "--workspace-id",
            WORKSPACE,
            AREA,
            "--category",
            "log",
            "--body",
            "Deployed to staging",
            "--tag",
            "release",
            "--supersedes",
            ITEM,
            "--deliverable-id",
            REQUEST,
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"workLogEntry","id":ITEM},"position":11}}),
        &format!("Created: workLogEntry {ITEM}\nChange: 11"),
        write(WorkspaceOperation::WorkLogAdd {
            project_id: AREA.parse().unwrap(),
            body: TrailText::try_from("Deployed to staging".to_owned()).unwrap(),
            tags: vec![TrailTag::try_from("release".to_owned()).unwrap()],
            category: WorkLogCategory::Log,
            supersedes: Some(ITEM.parse().unwrap()),
            deliverable_id: Some(REQUEST.parse().unwrap()),
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--acting-for", RemovedField::ActingFor),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_proposes_an_owner_decision_without_asking_for_a_direct_write() {
    use collaboration_client::switchboard_workspace_ports::work_trail_write_tools::OwnerDecisionDraft;
    assert_command_contract(
        &[
            "work-trail",
            "propose-owner-decision",
            "--workspace-id",
            WORKSPACE,
            AREA,
            "--body",
            "Publish the scoped decision",
            "--tag",
            "decision",
            "--supersedes",
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"ownerDecisionProposed","entryId":ITEM}}),
        &format!("Proposed owner decision {ITEM}. A signed-in person can review and record it."),
        write(WorkspaceOperation::ProposeOwnerDecision {
            draft: OwnerDecisionDraft {
                project_id: AREA.parse().unwrap(),
                body: "Publish the scoped decision".to_owned().try_into().unwrap(),
                tags: vec!["decision".to_owned().try_into().unwrap()],
                supersedes: Some(ITEM.parse().unwrap()),
                deliverable_id: None,
            },
        }),
        &[("--acting-for", RemovedField::ActingFor)],
    )
    .await;
}

#[tokio::test]
async fn cli_inbox_fetch_and_acknowledge_send_the_workspace_inbox_read_and_mark() {
    use collaboration_client::switchboard_workspace_ports::inbox_tools::{
        ChangePosition, PageLimit, ReadScope,
    };
    assert_command_contract(
        &[
            "inbox",
            "fetch",
            "--workspace-id",
            WORKSPACE,
            "--after",
            "4",
            "--limit",
            "20",
        ],
        &json!({"kind":"done","answer":{"kind":"inbox","entries":[],
            "nextAfterPosition":null,"readThrough":4}}),
        "Unread changes on this page: 0\n\nYou have read through change 4\n\nNo more unread changes",
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            operation: WorkspaceOperation::Inbox {
                thread_id: None,
                after: Some(ChangePosition::try_from(4).unwrap()),
                limit: PageLimit::try_from(20).unwrap(),
            },
        }),
        &[
            ("--area-id", RemovedField::InboxScope),
            ("--project-id", RemovedField::InboxScope),
        ],
    )
    .await;
    assert_command_contract(
        &[
            "inbox",
            "fetch",
            "--workspace-id",
            WORKSPACE,
            "--thread-id",
            ITEM,
            "--limit",
            "5",
        ],
        &json!({"kind":"done","answer":{"kind":"inbox","entries":[],
            "nextAfterPosition":null,"readThrough":9}}),
        "Unread changes on this page: 0\n\nYou have read through change 9\n\nNo more unread changes",
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            operation: WorkspaceOperation::Inbox {
                thread_id: Some(ITEM.parse().unwrap()),
                after: None,
                limit: PageLimit::try_from(5).unwrap(),
            },
        }),
        &[],
    )
    .await;
    assert_command_contract(
        &[
            "inbox",
            "acknowledge",
            "--workspace-id",
            WORKSPACE,
            "--through",
            "9",
            "--request-id",
            REQUEST,
        ],
        &json!({"kind":"done","answer":{"kind":"marked","scope":{"kind":"inbox"},"through":9}}),
        "Marked read: your inbox through change 9",
        write(WorkspaceOperation::MarkRead {
            scope: ReadScope::Inbox,
            through: ChangePosition::try_from(9).unwrap(),
        }),
        &[("--area-id", RemovedField::InboxScope)],
    )
    .await;
}

#[test]
fn unknown_subcommands_on_non_retired_link_groups_print_clap_usage_instead_of_launching_picker() {
    for group in ["area", "request"] {
        let plain = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args([group, "unknown-subcommand"])
            .output()
            .expect("CLI executes");
        assert_eq!(plain.status.code(), Some(2), "{group} unknown-subcommand");
        let stderr = String::from_utf8_lossy(&plain.stderr);
        assert!(
            stderr.contains("unrecognized subcommand")
                && stderr.contains(&format!("agent-collaboration {group}")),
            "expected clap usage for {group} unknown-subcommand, got stderr={stderr}"
        );

        let json = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args([group, "unknown-subcommand", "--json"])
            .output()
            .expect("CLI executes");
        assert_eq!(
            json.status.code(),
            Some(2),
            "{group} unknown-subcommand --json"
        );
        let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap_or_else(|e| {
            panic!(
                "{group} unknown-subcommand --json must answer JSON ({e}): stderr={}",
                String::from_utf8_lossy(&json.stderr)
            )
        });
        assert_eq!(value["error"]["kind"], "invalidField", "{value}");
        assert_eq!(value["error"]["stage"], "validation", "{value}");
    }
}

#[tokio::test]
async fn cli_link_commands_accept_switchboard_session_id_and_surface_actionable_recovery_errors() {
    use std::{os::unix::fs::PermissionsExt, sync::Arc};
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let empty_page = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}});
    let port = Arc::new(collaboration_service::FakeCentralToolPort::answering([
        super::served_link_commands::answered(&empty_page),
        super::served_link_commands::answered(&empty_page),
    ]));
    let link_tools =
        collaboration_service::collaboration_application::link_tool_operations::LinkToolOperations::new(
            Arc::new(
                collaboration_service::collaboration_application::message_operations::V0MessageAdmission::new(
                    super::served_link_commands::MACHINE.parse().unwrap(),
                    Arc::new(super::served_link_commands::OneKnownSession),
                ),
            ),
            port,
            Arc::new(router_clock::ManualClock::new(
                "2026-11-28T12:00:00Z".parse().unwrap(),
            )),
        );
    let application = collaboration_service::ApplicationFixture::new(
        "00000000-0000-4000-8000-000000000323",
        "00000000-0000-4000-8000-000000000324",
    )
    .unwrap()
    .build()
    .with_link_tools(link_tools);
    let api = collaboration_mcp::test_support::ServedCollaborationApi::start(
        directory.path(),
        application,
    )
    .unwrap();

    let run = |extra_env: &[(&str, &str)]| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"));
        command
            .args(["workspace", "list", "--limit", "5", "--service-directory"])
            .arg(directory.path())
            .env_remove("SWITCHBOARD_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CURSOR_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID");
        for (key, value) in extra_env {
            command.env(key, value);
        }
        command
    };

    // Fallback when no harness variable is exported.
    let fallback = run(&[(
        "SWITCHBOARD_SESSION_ID",
        super::served_link_commands::READER,
    )])
    .output()
    .await
    .unwrap();
    assert_eq!(fallback.status.code(), Some(0), "{fallback:?}");

    // Explicit override disambiguates conflicting nested harness variables.
    let override_out = run(&[
        (
            "SWITCHBOARD_SESSION_ID",
            super::served_link_commands::READER,
        ),
        ("CODEX_THREAD_ID", "nested-codex"),
        ("ANTIGRAVITY_CONVERSATION_ID", "nested-agy"),
    ])
    .output()
    .await
    .unwrap();
    assert_eq!(override_out.status.code(), Some(0), "{override_out:?}");

    // Unknown SWITCHBOARD_SESSION_ID is refused by Host admission with actionable recovery text.
    let unknown = run(&[("SWITCHBOARD_SESSION_ID", "not-admitted")])
        .output()
        .await
        .unwrap();
    assert_eq!(unknown.status.code(), Some(3), "{unknown:?}");
    let unknown_text = String::from_utf8_lossy(&unknown.stdout);
    assert!(
        unknown_text.contains("SWITCHBOARD_SESSION_ID")
            && unknown_text.contains("agent-collaboration whoami"),
        "expected recovery guidance on unknownSession, got: {unknown_text}"
    );

    // Missing all variables exits 2 with actionable recovery text naming all variables and whoami.
    let missing = run(&[]).output().await.unwrap();
    assert_eq!(missing.status.code(), Some(2), "{missing:?}");
    let missing_text = String::from_utf8_lossy(&missing.stderr);
    for required in [
        "SWITCHBOARD_SESSION_ID",
        "CODEX_THREAD_ID",
        "CLAUDE_CODE_SESSION_ID",
        "CURSOR_CONVERSATION_ID",
        "ANTIGRAVITY_CONVERSATION_ID",
        "agent-collaboration whoami",
    ] {
        assert!(
            missing_text.contains(required),
            "missing identity error omits {required}: {missing_text}"
        );
    }

    api.stop().await.unwrap();
}
