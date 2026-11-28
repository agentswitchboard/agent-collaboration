//! `workspace_list` over MCP.
use collaboration_protocol::central_tool_port::{
    CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_protocol::workspace_list_tools::{ListCursor, ListOrder, PageLimit};
use serde_json::{Value, json};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

fn args() -> Value {
    json!({"callerSessionId":READER,"includeArchived":true,
        "cursor":{"order":"oldestFirst"},"limit":25})
}

#[tokio::test]
async fn workspace_list_is_a_success_only_for_central_s_done_answer_and_names_no_workspace() {
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}});
    assert_success_only_for_done(
        "workspace_list",
        args(),
        &done,
        "Items on this page: 0\n\nNo more items",
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: None,
            operation: WorkspaceOperation::List {
                query: ListQuery::Workspaces {
                    include_archived: true,
                },
                cursor: ListCursor::start(ListOrder::OldestFirst),
                limit: PageLimit::try_from(25).unwrap(),
            },
        }),
    )
    .await;
}

#[tokio::test]
async fn workspace_list_refuses_a_workspace_id_and_other_bad_input_before_central() {
    let args = args();
    assert_refused_before_central(
        "workspace_list",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "workspaceId", json!(WORKSPACE)),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "limit"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}
