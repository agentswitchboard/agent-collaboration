//! `project_show` and `post_show` over MCP.
use central_tool_port::{CentralToolPayload, ItemRef, WorkspaceOperation, WorkspaceRequest};
use serde_json::{Value, json};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

const PROJECT: &str = "019a0000-0000-7000-8000-000000000066";
const POST: &str = "019a0000-0000-7000-8000-000000000067";
const OTHER: &str = "019a0000-0000-7000-8000-000000000068";

fn show(item: ItemRef) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: None,
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation: WorkspaceOperation::Show { item },
    })
}

/// The refusals every show tool shares, for `id_field` naming its item.
fn shared_refusals(args: &Value, id_field: &str) -> Vec<(Value, Value)> {
    vec![
        (
            with(args, "protocolVersion", json!(1)),
            json!({"kind":"removedInput","field":"protocolVersion"}),
        ),
        (
            without(args, "callerSessionId"),
            json!({"kind":"invalidArguments"}),
        ),
        (
            without(args, "workspaceId"),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, id_field, json!("not-a-uuid")),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "unexpected", json!(true)),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "callerSessionId", json!("someone-else")),
            json!({"kind":"caller","reason":"unknownSession"}),
        ),
    ]
}

#[tokio::test]
async fn project_show_is_a_success_only_for_central_s_done_answer() {
    let done = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"project","item":{
        "projectId":PROJECT,"areaId":OTHER,"title":"Router release","description":"Ship it",
        "status":"open","lead":OTHER}}}});
    let text = format!(
        "Project: Router release\nStatus: open\nProject ID: {PROJECT}\nArea ID: {OTHER}\nLead: Unknown actor\nDescription: Ship it"
    );
    assert_success_only_for_done(
        "project_show",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT}),
        &done,
        &text,
        show(ItemRef::Project(PROJECT.parse().unwrap())),
    )
    .await;
}

#[tokio::test]
async fn project_show_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT});
    assert_refused_before_central("project_show", shared_refusals(&args, "projectId")).await;
}

#[tokio::test]
async fn post_show_is_a_success_only_for_central_s_done_answer() {
    let done = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"post","item":{
        "postId":POST,"threadId":OTHER,"author":OTHER,"body":"Shipped","addressees":[]}}}});
    let text = format!("Post ID: {POST}\nThread ID: {OTHER}\nAuthor: Unknown actor\nText: Shipped");
    assert_success_only_for_done(
        "post_show",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"postId":POST}),
        &done,
        &text,
        show(ItemRef::Post(POST.parse().unwrap())),
    )
    .await;
}

#[tokio::test]
async fn post_show_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"postId":POST});
    assert_refused_before_central("post_show", shared_refusals(&args, "postId")).await;
}

#[tokio::test]
async fn initiative_show_names_the_ordered_projects() {
    let done = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"initiative","item":{
        "initiativeId":OTHER,"name":"Release","description":"Plan","status":"open","projectIds":[PROJECT,POST]}}}});
    let args = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"initiativeId":OTHER});
    let text = format!(
        "Initiative: Release\nStatus: open\nInitiative ID: {OTHER}\nProjects in order: {PROJECT}, {POST}\nDescription: Plan"
    );
    assert_success_only_for_done(
        "initiative_show",
        args.clone(),
        &done,
        &text,
        show(ItemRef::Initiative(OTHER.parse().unwrap())),
    )
    .await;
    assert_refused_before_central("initiative_show", shared_refusals(&args, "initiativeId")).await;
}
