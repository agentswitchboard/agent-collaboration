//! `area_update`, `area_archive`, `project_update`, `project_set_status`, `deliverable_create`,
//! `issue_create`, `issue_update` and `issue_set_status` over MCP: each is a success only for
//! Central's done answer, and removed, unknown or bad input is refused before Central.
use central_tool_port::{CentralToolPayload, WorkspaceOperation, WorkspaceRequest};
use serde_json::{Value, json};
use switchboard_workspace_ports::work_item_write_tools::IssueTitle;
use switchboard_workspace_ports::workspace_write_tools::{Description, ResourceName, WorkStatus};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

const AREA: &str = "019a0000-0000-7000-8000-000000000170";
const PROJECT: &str = "019a0000-0000-7000-8000-000000000171";
const DELIVERABLE: &str = "019a0000-0000-7000-8000-000000000172";
const ISSUE: &str = "019a0000-0000-7000-8000-000000000173";
const REQUEST: &str = "019a0000-0000-7000-8000-000000000174";

fn write(operation: WorkspaceOperation) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: Some(REQUEST.parse().unwrap()),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation,
    })
}

fn name(value: &str) -> ResourceName {
    ResourceName::try_from(value.to_owned()).unwrap()
}

fn issue_title(value: &str) -> IssueTitle {
    IssueTitle::try_from(value.to_owned()).unwrap()
}

/// Central's done answer and its text for a write to one item.
fn done(change: &str, kind: &str, id: &str, position: u64) -> (Value, String) {
    let heading = match change {
        "created" => "Created",
        _ => "Updated",
    };
    (
        json!({"kind":"done","answer":{"kind":change,"item":{"kind":kind,"id":id},"position":position}}),
        format!("{heading}: {kind} {id}\nChange: {position}"),
    )
}

/// The refusals every one of these writes shares: its removed inputs, an unknown field, a bad
/// request ID and an unknown caller.
fn shared_refusals(args: &Value) -> Vec<(Value, Value)> {
    vec![
        (
            with(args, "protocolVersion", json!(1)),
            json!({"kind":"removedInput","field":"protocolVersion"}),
        ),
        (
            with(args, "actingFor", json!("human:owner")),
            json!({"kind":"removedInput","field":"actingFor"}),
        ),
        (
            with(args, "redacted", json!(true)),
            json!({"kind":"invalidArguments"}),
        ),
        (
            without(args, "workspaceId"),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "requestId", json!("not-a-uuid")),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "callerSessionId", json!("someone-else")),
            json!({"kind":"caller","reason":"unknownSession"}),
        ),
    ]
}

/// `shared_refusals` plus the tool's own invalid inputs.
async fn assert_refusals(tool: &str, args: &Value, own: Vec<(Value, Value)>) {
    let mut cases = shared_refusals(args);
    cases.extend(own);
    assert_refused_before_central(tool, cases).await;
}

fn area_update_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,
        "name":"Platform","description":"Platform engineering","requestId":REQUEST})
}

#[tokio::test]
async fn area_update_is_a_success_only_for_central_s_done_answer() {
    let (answer, text) = done("updated", "area", AREA, 8);
    let update = |description: Option<&str>| {
        write(WorkspaceOperation::UpdateArea {
            area_id: AREA.parse().unwrap(),
            name: name("Platform"),
            description: description
                .map(|description| Description::try_from(description.to_owned()).unwrap()),
        })
    };
    assert_success_only_for_done(
        "area_update",
        area_update_args(),
        &answer,
        &text,
        update(Some("Platform engineering")),
    )
    .await;
    assert_success_only_for_done(
        "area_update",
        without(&area_update_args(), "description"),
        &answer,
        &text,
        update(None),
    )
    .await;
}

#[tokio::test]
async fn area_update_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = area_update_args();
    assert_refusals(
        "area_update",
        &args,
        vec![
            (without(&args, "areaId"), json!({"kind":"invalidArguments"})),
            (without(&args, "name"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "name", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "description", json!("   ")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn area_archive_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,"requestId":REQUEST})
}

#[tokio::test]
async fn area_archive_is_a_success_only_for_central_s_done_answer() {
    let (answer, text) = done("updated", "area", AREA, 9);
    assert_success_only_for_done(
        "area_archive",
        area_archive_args(),
        &answer,
        &text,
        write(WorkspaceOperation::ArchiveArea {
            area_id: AREA.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn area_archive_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = area_archive_args();
    assert_refusals(
        "area_archive",
        &args,
        vec![
            (without(&args, "areaId"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "areaId", json!("not-an-area")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn project_update_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT,
        "title":"Release 0.3","description":"Next release","requestId":REQUEST})
}

#[tokio::test]
async fn project_update_is_a_success_only_for_central_s_done_answer() {
    let (answer, text) = done("updated", "project", PROJECT, 10);
    let update = |description: Option<&str>| {
        write(WorkspaceOperation::UpdateProject {
            project_id: PROJECT.parse().unwrap(),
            title: name("Release 0.3"),
            description: description
                .map(|description| Description::try_from(description.to_owned()).unwrap()),
        })
    };
    assert_success_only_for_done(
        "project_update",
        project_update_args(),
        &answer,
        &text,
        update(Some("Next release")),
    )
    .await;
    assert_success_only_for_done(
        "project_update",
        without(&project_update_args(), "description"),
        &answer,
        &text,
        update(None),
    )
    .await;
}

#[tokio::test]
async fn project_update_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = project_update_args();
    assert_refusals(
        "project_update",
        &args,
        vec![
            (
                without(&args, "projectId"),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "title"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "title", json!(" ")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "description", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn project_status_args(status: &str) -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT,
        "status":status,"requestId":REQUEST})
}

#[tokio::test]
async fn project_set_status_sends_each_status_and_words_an_unchanged_answer() {
    let (updated, updated_text) = done("updated", "project", PROJECT, 11);
    for (wire, status) in [
        ("backlog", WorkStatus::Backlog),
        ("open", WorkStatus::Open),
        ("onHold", WorkStatus::OnHold),
        ("closed", WorkStatus::Closed),
    ] {
        assert_success_only_for_done(
            "project_set_status",
            project_status_args(wire),
            &updated,
            &updated_text,
            write(WorkspaceOperation::SetProjectStatus {
                project_id: PROJECT.parse().unwrap(),
                status,
            }),
        )
        .await;
    }
    assert_success_only_for_done(
        "project_set_status",
        project_status_args("open"),
        &json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":"project","id":PROJECT}}}),
        &format!("Unchanged: project {PROJECT} was already in that state"),
        write(WorkspaceOperation::SetProjectStatus {
            project_id: PROJECT.parse().unwrap(),
            status: WorkStatus::Open,
        }),
    )
    .await;
}

#[tokio::test]
async fn project_set_status_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = project_status_args("open");
    assert_refusals(
        "project_set_status",
        &args,
        vec![
            (without(&args, "status"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "status", json!("done")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "status", json!("on-hold")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn deliverable_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT,
        "title":"Signed builds","requestId":REQUEST})
}

#[tokio::test]
async fn deliverable_create_is_a_success_only_for_central_s_done_answer() {
    let (answer, text) = done("created", "deliverable", DELIVERABLE, 12);
    assert_success_only_for_done(
        "deliverable_create",
        deliverable_args(),
        &answer,
        &text,
        write(WorkspaceOperation::CreateDeliverable {
            project_id: PROJECT.parse().unwrap(),
            title: name("Signed builds"),
        }),
    )
    .await;
}

#[tokio::test]
async fn deliverable_create_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = deliverable_args();
    assert_refusals(
        "deliverable_create",
        &args,
        vec![
            (
                without(&args, "projectId"),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "title"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "title", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn issue_create_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"deliverableId":DELIVERABLE,
        "title":"Notarize the tarball","requestId":REQUEST})
}

#[tokio::test]
async fn issue_create_is_a_success_only_for_central_s_done_answer() {
    let (answer, text) = done("created", "issue", ISSUE, 13);
    assert_success_only_for_done(
        "issue_create",
        issue_create_args(),
        &answer,
        &text,
        write(WorkspaceOperation::CreateIssue {
            deliverable_id: DELIVERABLE.parse().unwrap(),
            title: issue_title("Notarize the tarball"),
        }),
    )
    .await;
}

#[tokio::test]
async fn issue_create_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = issue_create_args();
    assert_refusals(
        "issue_create",
        &args,
        vec![
            (
                without(&args, "deliverableId"),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "title"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "title", json!("a\u{0007}bell")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn issue_update_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"issueId":ISSUE,
        "title":"Sign and notarize the tarball","requestId":REQUEST})
}

#[tokio::test]
async fn issue_update_is_a_success_only_for_central_s_done_answer() {
    let (answer, text) = done("updated", "issue", ISSUE, 14);
    assert_success_only_for_done(
        "issue_update",
        issue_update_args(),
        &answer,
        &text,
        write(WorkspaceOperation::UpdateIssue {
            issue_id: ISSUE.parse().unwrap(),
            title: issue_title("Sign and notarize the tarball"),
        }),
    )
    .await;
}

#[tokio::test]
async fn issue_update_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = issue_update_args();
    assert_refusals(
        "issue_update",
        &args,
        vec![
            (
                without(&args, "issueId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "title", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "description", json!("not an issue field")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn issue_status_args(status: &str) -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"issueId":ISSUE,
        "status":status,"requestId":REQUEST})
}

#[tokio::test]
async fn issue_set_status_sends_each_status_and_words_an_unchanged_answer() {
    let (updated, updated_text) = done("updated", "issue", ISSUE, 15);
    for (wire, status) in [
        ("backlog", WorkStatus::Backlog),
        ("open", WorkStatus::Open),
        ("onHold", WorkStatus::OnHold),
        ("closed", WorkStatus::Closed),
    ] {
        assert_success_only_for_done(
            "issue_set_status",
            issue_status_args(wire),
            &updated,
            &updated_text,
            write(WorkspaceOperation::SetIssueStatus {
                issue_id: ISSUE.parse().unwrap(),
                status,
            }),
        )
        .await;
    }
    assert_success_only_for_done(
        "issue_set_status",
        issue_status_args("closed"),
        &json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":"issue","id":ISSUE}}}),
        &format!("Unchanged: issue {ISSUE} was already in that state"),
        write(WorkspaceOperation::SetIssueStatus {
            issue_id: ISSUE.parse().unwrap(),
            status: WorkStatus::Closed,
        }),
    )
    .await;
}

#[tokio::test]
async fn issue_set_status_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = issue_status_args("closed");
    assert_refusals(
        "issue_set_status",
        &args,
        vec![
            (without(&args, "status"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "status", json!("Closed")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}
