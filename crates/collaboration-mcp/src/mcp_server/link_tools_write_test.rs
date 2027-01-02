//! Thread resolution, reopening and leaving over MCP.
use central_tool_port::{CentralToolPayload, WorkspaceOperation, WorkspaceRequest};
use serde_json::{Value, json};
use switchboard_workspace_ports::thread_write_tools::PostText;

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

const THREAD: &str = "019a0000-0000-7000-8000-00000000006c";
const REQUEST: &str = "019a0000-0000-7000-8000-00000000006d";

fn updated_thread() -> (Value, String) {
    (
        json!({"kind":"done","answer":{"kind":"updated",
            "item":{"kind":"thread","id":THREAD},"position":8}}),
        format!("Updated: thread {THREAD}\nChange: 8"),
    )
}

fn write(operation: WorkspaceOperation) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: Some(REQUEST.parse().unwrap()),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation,
    })
}

/// The refusals all three thread writes share.
fn write_refusals(args: &Value) -> Vec<(Value, Value)> {
    vec![
        (
            with(args, "protocolVersion", json!(1)),
            json!({"kind":"removedInput","field":"protocolVersion"}),
        ),
        (
            with(args, "projectId", json!(THREAD)),
            json!({"kind":"removedInput","field":"projectQualifier"}),
        ),
        (
            with(args, "project", json!("router")),
            json!({"kind":"removedInput","field":"projectQualifier"}),
        ),
        (
            with(args, "requestId", json!("not-a-uuid")),
            json!({"kind":"invalidArguments"}),
        ),
        (
            without(args, "threadId"),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "callerSessionId", json!("someone-else")),
            json!({"kind":"caller","reason":"unknownSession"}),
        ),
    ]
}

fn resolve_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"threadId":THREAD,
        "reason":"Shipped in 0.2","requestId":REQUEST})
}

fn thread_target_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"threadId":THREAD,"requestId":REQUEST})
}

#[tokio::test]
async fn thread_resolve_is_a_success_only_for_central_s_done_answer() {
    let (done, text) = updated_thread();
    assert_success_only_for_done(
        "thread_resolve",
        resolve_args(),
        &done,
        &text,
        write(WorkspaceOperation::ResolveThread {
            thread_id: THREAD.parse().unwrap(),
            closing_post: Some(PostText::try_from("Shipped in 0.2".to_owned()).unwrap()),
        }),
    )
    .await;
}

#[tokio::test]
async fn thread_resolve_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = resolve_args();
    let mut cases = write_refusals(&args);
    cases.extend([
        (
            with(&args, "actingFor", json!("human:owner")),
            json!({"kind":"removedInput","field":"actingFor"}),
        ),
        (without(&args, "reason"), json!({"kind":"invalidArguments"})),
        (
            with(&args, "reason", json!("")),
            json!({"kind":"invalidArguments"}),
        ),
    ]);
    assert_refused_before_central("thread_resolve", cases).await;
}

#[tokio::test]
async fn thread_leave_is_a_success_only_for_central_s_done_answer() {
    let (done, text) = updated_thread();
    assert_success_only_for_done(
        "thread_leave",
        thread_target_args(),
        &done,
        &text,
        write(WorkspaceOperation::LeaveThread {
            thread_id: THREAD.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn thread_leave_refuses_after_leave_to_and_resolve_by_name_before_central() {
    let args = thread_target_args();
    let mut cases = write_refusals(&args);
    for (name, value) in [
        ("afterLeave", json!({"kind":"resolve"})),
        ("to", json!("someone")),
        ("resolve", json!(true)),
    ] {
        cases.push((
            with(&args, name, value),
            json!({"kind":"removedInput","field":"afterLeave"}),
        ));
    }
    assert_refused_before_central("thread_leave", cases).await;
}

#[tokio::test]
async fn thread_reopen_refuses_qualifiers_and_unadmitted_callers_before_central() {
    let args = thread_target_args();
    let mut cases = write_refusals(&args);
    cases.push((
        with(&args, "actingFor", json!("owner")),
        json!({"kind":"removedInput","field":"actingFor"}),
    ));
    assert_refused_before_central("thread_reopen", cases).await;
}

#[tokio::test]
async fn initiative_project_order_must_be_explicit_and_well_formed() {
    let args = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"initiativeId":THREAD,"requestId":REQUEST});
    let invalid = json!({"kind":"invalidArguments"});
    assert_refused_before_central(
        "initiative_set_projects",
        vec![
            (args.clone(), invalid.clone()),
            (with(&args, "projectIds", json!(["invalid"])), invalid),
            (
                with(
                    &with(&args, "projectIds", json!([])),
                    "actingFor",
                    json!("owner"),
                ),
                json!({"kind":"removedInput","field":"actingFor"}),
            ),
        ],
    )
    .await;
}
