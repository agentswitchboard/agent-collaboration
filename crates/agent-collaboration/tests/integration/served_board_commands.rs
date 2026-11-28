//! `thread create`, `thread join` and `area list`: the board loop's first steps, through the
//! real binary over a served socket.
use collaboration_client::protocol::central_tool_port::{
    CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_client::protocol::link_tool_result::RemovedField;
use collaboration_client::protocol::thread_write_tools::{MemberRole, PostText, ResourceName};
use collaboration_client::protocol::workspace_list_tools::{ListCursor, ListOrder, PageLimit};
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
