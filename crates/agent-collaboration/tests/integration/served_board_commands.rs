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
