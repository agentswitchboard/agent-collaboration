//! `work_trail_show` over MCP.
use collaboration_protocol::central_tool_port::{
    CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_protocol::workspace_list_tools::{ListCursor, ListOrder, PageLimit, TrailTag};
use serde_json::{Value, json};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

const PROJECT: &str = "019a0000-0000-7000-8000-00000000006b";

fn args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT,
        "tags":["decision"],"cursor":{"order":"newestFirst"},"limit":10})
}

fn work_log(tags: Vec<TrailTag>) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: None,
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation: WorkspaceOperation::List {
            query: ListQuery::WorkLog {
                project_id: PROJECT.parse().unwrap(),
                tags,
            },
            cursor: ListCursor::start(ListOrder::NewestFirst),
            limit: PageLimit::try_from(10).unwrap(),
        },
    })
}

#[tokio::test]
async fn work_trail_show_is_a_success_only_for_central_s_done_answer() {
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}});
    assert_success_only_for_done(
        "work_trail_show",
        args(),
        &done,
        "Items on this page: 0\n\nNo more items",
        work_log(vec![TrailTag::try_from("decision".to_owned()).unwrap()]),
    )
    .await;
}

#[tokio::test]
async fn work_trail_show_without_tags_reads_every_entry() {
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}});
    assert_success_only_for_done(
        "work_trail_show",
        without(&args(), "tags"),
        &done,
        "Items on this page: 0\n\nNo more items",
        work_log(Vec::new()),
    )
    .await;
}

#[tokio::test]
async fn work_trail_show_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = args();
    assert_refused_before_central(
        "work_trail_show",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "rangeTop", json!(3)),
                json!({"kind":"removedInput","field":"rangeTop"}),
            ),
            (
                without(&args, "projectId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "tags", json!([""])),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "cursor"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}
