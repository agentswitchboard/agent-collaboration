//! `role_*`, `dependency_*`, `backlog_*` and `reference_*` over served MCP: each is a success
//! only for Central's done answer, and removed, unknown or bad input is refused before Central.
use central_tool_port::{CentralToolPayload, ItemRef, WorkspaceOperation, WorkspaceRequest};
use serde_json::{Value, json};
use switchboard_workspace_ports::backlog_write_tools::{
    Description, ReferenceTarget, ResourceName,
};
use switchboard_workspace_ports::reference_write_tools::ReferenceSource;
use switchboard_workspace_ports::role_write_tools::{ActorRef, DeliverableRole, ProjectRole};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

const AREA: &str = "019a0000-0000-7000-8000-000000000270";
const PROJECT: &str = "019a0000-0000-7000-8000-000000000271";
const DELIVERABLE: &str = "019a0000-0000-7000-8000-000000000272";
const OTHER_DELIVERABLE: &str = "019a0000-0000-7000-8000-000000000273";
const DEPENDENCY: &str = "019a0000-0000-7000-8000-000000000274";
const BACKLOG_ITEM: &str = "019a0000-0000-7000-8000-000000000275";
const REFERENCE: &str = "019a0000-0000-7000-8000-000000000276";
const LINK: &str = "019a0000-0000-7000-8000-000000000277";
const REQUEST: &str = "019a0000-0000-7000-8000-000000000278";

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

fn description(value: &str) -> Description {
    Description::try_from(value.to_owned()).unwrap()
}

/// Central's done answer and its text for a write to one item.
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
            with(args, "extraField", json!(true)),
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

async fn assert_refusals(tool: &str, args: &Value, own: Vec<(Value, Value)>) {
    let mut cases = shared_refusals(args);
    cases.extend(own);
    assert_refused_before_central(tool, cases).await;
}

fn role_project_grant_args(role: &str) -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT,
        "role":role,"holder":{"kind":"me"},"requestId":REQUEST})
}

#[tokio::test]
async fn role_project_grant_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "project", PROJECT, 8);
    for (wire, role) in [
        ("lead", ProjectRole::Lead),
        ("advisor", ProjectRole::Advisor),
    ] {
        assert_success_only_for_done(
            "role_project_grant",
            role_project_grant_args(wire),
            &updated,
            &updated_text,
            write(WorkspaceOperation::GrantProjectRole {
                project_id: PROJECT.parse().unwrap(),
                role,
                holder: ActorRef::Me,
            }),
        )
        .await;
    }
    assert_success_only_for_done(
        "role_project_grant",
        role_project_grant_args("advisor"),
        &json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":"project","id":PROJECT}}}),
        &format!("Unchanged: project {PROJECT} was already in that state"),
        write(WorkspaceOperation::GrantProjectRole {
            project_id: PROJECT.parse().unwrap(),
            role: ProjectRole::Advisor,
            holder: ActorRef::Me,
        }),
    )
    .await;
}

#[tokio::test]
async fn role_project_grant_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = role_project_grant_args("advisor");
    assert_refusals(
        "role_project_grant",
        &args,
        vec![
            (
                without(&args, "projectId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "role", json!("implementer")),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "holder"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "holder", json!({"kind":"unknown"})),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn role_project_release_args(role: &str) -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":PROJECT,
        "role":role,"requestId":REQUEST})
}

#[tokio::test]
async fn role_project_release_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "project", PROJECT, 9);
    assert_success_only_for_done(
        "role_project_release",
        role_project_release_args("advisor"),
        &updated,
        &updated_text,
        write(WorkspaceOperation::ReleaseProjectRole {
            project_id: PROJECT.parse().unwrap(),
            role: ProjectRole::Advisor,
        }),
    )
    .await;
    assert_success_only_for_done(
        "role_project_release",
        role_project_release_args("advisor"),
        &json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":"project","id":PROJECT}}}),
        &format!("Unchanged: project {PROJECT} was already in that state"),
        write(WorkspaceOperation::ReleaseProjectRole {
            project_id: PROJECT.parse().unwrap(),
            role: ProjectRole::Advisor,
        }),
    )
    .await;
}

#[tokio::test]
async fn role_project_release_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = role_project_release_args("advisor");
    assert_refusals(
        "role_project_release",
        &args,
        vec![
            (
                without(&args, "projectId"),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "role"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "role", json!("owner")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn role_deliverable_grant_args(role: &str) -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"deliverableId":DELIVERABLE,
        "role":role,"holder":{"kind":"me"},"requestId":REQUEST})
}

#[tokio::test]
async fn role_deliverable_grant_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "deliverable", DELIVERABLE, 10);
    for (wire, role) in [
        ("implementer", DeliverableRole::Implementer),
        ("verifier", DeliverableRole::Verifier),
        ("reviewer", DeliverableRole::Reviewer),
    ] {
        assert_success_only_for_done(
            "role_deliverable_grant",
            role_deliverable_grant_args(wire),
            &updated,
            &updated_text,
            write(WorkspaceOperation::GrantDeliverableRole {
                deliverable_id: DELIVERABLE.parse().unwrap(),
                role,
                holder: ActorRef::Me,
            }),
        )
        .await;
    }
}

#[tokio::test]
async fn role_deliverable_grant_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = role_deliverable_grant_args("implementer");
    assert_refusals(
        "role_deliverable_grant",
        &args,
        vec![
            (
                without(&args, "deliverableId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "role", json!("lead")),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "holder"), json!({"kind":"invalidArguments"})),
        ],
    )
    .await;
}

fn role_deliverable_release_args(role: &str) -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"deliverableId":DELIVERABLE,
        "role":role,"requestId":REQUEST})
}

#[tokio::test]
async fn role_deliverable_release_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "deliverable", DELIVERABLE, 11);
    assert_success_only_for_done(
        "role_deliverable_release",
        role_deliverable_release_args("verifier"),
        &updated,
        &updated_text,
        write(WorkspaceOperation::ReleaseDeliverableRole {
            deliverable_id: DELIVERABLE.parse().unwrap(),
            role: DeliverableRole::Verifier,
        }),
    )
    .await;
}

#[tokio::test]
async fn role_deliverable_release_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = role_deliverable_release_args("reviewer");
    assert_refusals(
        "role_deliverable_release",
        &args,
        vec![
            (
                without(&args, "deliverableId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "role", json!("advisor")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn dependency_add_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "blocking":DELIVERABLE,"blocked":OTHER_DELIVERABLE,"requestId":REQUEST})
}

#[tokio::test]
async fn dependency_add_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "deliverable", OTHER_DELIVERABLE, 12);
    assert_success_only_for_done(
        "dependency_add",
        dependency_add_args(),
        &updated,
        &updated_text,
        write(WorkspaceOperation::AddDependency {
            blocking: DELIVERABLE.parse().unwrap(),
            blocked: OTHER_DELIVERABLE.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn dependency_add_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = dependency_add_args();
    assert_refusals(
        "dependency_add",
        &args,
        vec![
            (
                without(&args, "blocking"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                without(&args, "blocked"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "blocking", json!("not-a-uuid")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn dependency_remove_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "dependencyId":DEPENDENCY,"requestId":REQUEST})
}

#[tokio::test]
async fn dependency_remove_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "deliverable", OTHER_DELIVERABLE, 13);
    assert_success_only_for_done(
        "dependency_remove",
        dependency_remove_args(),
        &updated,
        &updated_text,
        write(WorkspaceOperation::RemoveDependency {
            dependency_id: DEPENDENCY.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn dependency_remove_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = dependency_remove_args();
    assert_refusals(
        "dependency_remove",
        &args,
        vec![
            (
                without(&args, "dependencyId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "dependencyId", json!("bad")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn backlog_add_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,
        "title":"Audit logging","description":"Capture structured audit trails","requestId":REQUEST})
}

#[tokio::test]
async fn backlog_add_is_a_success_only_for_central_s_done_answer() {
    let (created, created_text) = done("created", "backlogItem", BACKLOG_ITEM, 14);
    assert_success_only_for_done(
        "backlog_add",
        backlog_add_args(),
        &created,
        &created_text,
        write(WorkspaceOperation::AddBacklogItem {
            area_id: AREA.parse().unwrap(),
            title: name("Audit logging"),
            description: description("Capture structured audit trails"),
        }),
    )
    .await;
}

#[tokio::test]
async fn backlog_add_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = backlog_add_args();
    assert_refusals(
        "backlog_add",
        &args,
        vec![
            (without(&args, "areaId"), json!({"kind":"invalidArguments"})),
            (without(&args, "title"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "title", json!("   ")),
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

fn backlog_update_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"itemId":BACKLOG_ITEM,
        "title":"Audit logging v2","description":"Structured audit trails with correlation","requestId":REQUEST})
}

#[tokio::test]
async fn backlog_update_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "backlogItem", BACKLOG_ITEM, 15);
    assert_success_only_for_done(
        "backlog_update",
        backlog_update_args(),
        &updated,
        &updated_text,
        write(WorkspaceOperation::UpdateBacklogItem {
            item_id: BACKLOG_ITEM.parse().unwrap(),
            title: name("Audit logging v2"),
            description: description("Structured audit trails with correlation"),
        }),
    )
    .await;
}

#[tokio::test]
async fn backlog_update_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = backlog_update_args();
    assert_refusals(
        "backlog_update",
        &args,
        vec![
            (without(&args, "itemId"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "title", json!("")),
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

fn backlog_remove_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"itemId":BACKLOG_ITEM,"requestId":REQUEST})
}

#[tokio::test]
async fn backlog_remove_is_a_success_only_for_central_s_done_answer() {
    let (removed, removed_text) = done("removed", "backlogItem", BACKLOG_ITEM, 16);
    assert_success_only_for_done(
        "backlog_remove",
        backlog_remove_args(),
        &removed,
        &removed_text,
        write(WorkspaceOperation::RemoveBacklogItem {
            item_id: BACKLOG_ITEM.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn backlog_remove_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = backlog_remove_args();
    assert_refusals(
        "backlog_remove",
        &args,
        vec![
            (without(&args, "itemId"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "itemId", json!("not-an-item")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn backlog_close_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"itemId":BACKLOG_ITEM,
        "note":"Superseded by project","link":{"kind":"project","id":PROJECT},"requestId":REQUEST})
}

#[tokio::test]
async fn backlog_close_is_a_success_only_for_central_s_done_answer() {
    let (updated, updated_text) = done("updated", "backlogItem", BACKLOG_ITEM, 17);
    assert_success_only_for_done(
        "backlog_close",
        backlog_close_args(),
        &updated,
        &updated_text,
        write(WorkspaceOperation::CloseBacklogItem {
            item_id: BACKLOG_ITEM.parse().unwrap(),
            note: description("Superseded by project"),
            link: Some(ItemRef::Project(PROJECT.parse().unwrap())),
        }),
    )
    .await;
    assert_success_only_for_done(
        "backlog_close",
        without(&backlog_close_args(), "link"),
        &updated,
        &updated_text,
        write(WorkspaceOperation::CloseBacklogItem {
            item_id: BACKLOG_ITEM.parse().unwrap(),
            note: description("Superseded by project"),
            link: None,
        }),
    )
    .await;
}

#[tokio::test]
async fn backlog_close_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = backlog_close_args();
    assert_refusals(
        "backlog_close",
        &args,
        vec![
            (without(&args, "itemId"), json!({"kind":"invalidArguments"})),
            (without(&args, "note"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "note", json!("  \t ")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "link", json!({"kind":"reference","id":REFERENCE})),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "link", json!({"kind":"workspace","id":WORKSPACE})),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn reference_add_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "source":{"kind":"deliverable","id":DELIVERABLE},
        "target":{"kind":"project","id":PROJECT},
        "details":{"relation":"implements"},
        "requestId":REQUEST})
}

#[tokio::test]
async fn reference_add_is_a_success_only_for_central_s_done_answer() {
    let (created, created_text) = done("created", "reference", REFERENCE, 18);
    let target = ReferenceTarget::try_from(ItemRef::Project(PROJECT.parse().unwrap())).unwrap();
    assert_success_only_for_done(
        "reference_add",
        reference_add_args(),
        &created,
        &created_text,
        write(WorkspaceOperation::AddReference {
            source: ReferenceSource::Deliverable(DELIVERABLE.parse().unwrap()),
            target: target.clone(),
            details: Some(json!({"relation":"implements"})),
        }),
    )
    .await;
    assert_success_only_for_done(
        "reference_add",
        without(&reference_add_args(), "details"),
        &created,
        &created_text,
        write(WorkspaceOperation::AddReference {
            source: ReferenceSource::Deliverable(DELIVERABLE.parse().unwrap()),
            target,
            details: None,
        }),
    )
    .await;
}

#[tokio::test]
async fn reference_add_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = reference_add_args();
    assert_refusals(
        "reference_add",
        &args,
        vec![
            (without(&args, "source"), json!({"kind":"invalidArguments"})),
            (without(&args, "target"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "source", json!({"kind":"area","id":AREA})),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "target", json!({"kind":"link","id":LINK})),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn reference_remove_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"referenceId":REFERENCE,"requestId":REQUEST})
}

#[tokio::test]
async fn reference_remove_is_a_success_only_for_central_s_done_answer() {
    let (removed, removed_text) = done("removed", "reference", REFERENCE, 19);
    assert_success_only_for_done(
        "reference_remove",
        reference_remove_args(),
        &removed,
        &removed_text,
        write(WorkspaceOperation::RemoveReference {
            reference_id: REFERENCE.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn reference_remove_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = reference_remove_args();
    assert_refusals(
        "reference_remove",
        &args,
        vec![
            (
                without(&args, "referenceId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "referenceId", json!("not-a-ref")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn reference_link_add_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "source":{"kind":"deliverable","id":DELIVERABLE},
        "url":"https://example.invalid/spec",
        "title":"Design spec",
        "details":{"section":"4.2"},
        "requestId":REQUEST})
}

#[tokio::test]
async fn reference_link_add_is_a_success_only_for_central_s_done_answer() {
    let (created, created_text) = done("created", "link", LINK, 20);
    assert_success_only_for_done(
        "reference_link_add",
        reference_link_add_args(),
        &created,
        &created_text,
        write(WorkspaceOperation::AddLink {
            source: ReferenceSource::Deliverable(DELIVERABLE.parse().unwrap()),
            url: "https://example.invalid/spec".to_owned(),
            title: "Design spec".to_owned(),
            details: Some(json!({"section":"4.2"})),
        }),
    )
    .await;
    assert_success_only_for_done(
        "reference_link_add",
        without(&reference_link_add_args(), "details"),
        &created,
        &created_text,
        write(WorkspaceOperation::AddLink {
            source: ReferenceSource::Deliverable(DELIVERABLE.parse().unwrap()),
            url: "https://example.invalid/spec".to_owned(),
            title: "Design spec".to_owned(),
            details: None,
        }),
    )
    .await;
}

#[tokio::test]
async fn reference_link_add_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = reference_link_add_args();
    assert_refusals(
        "reference_link_add",
        &args,
        vec![
            (without(&args, "source"), json!({"kind":"invalidArguments"})),
            (without(&args, "url"), json!({"kind":"invalidArguments"})),
            (without(&args, "title"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "source", json!({"kind":"project","id":PROJECT})),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

fn reference_link_remove_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"linkId":LINK,"requestId":REQUEST})
}

#[tokio::test]
async fn reference_link_remove_is_a_success_only_for_central_s_done_answer() {
    let (removed, removed_text) = done("removed", "link", LINK, 21);
    assert_success_only_for_done(
        "reference_link_remove",
        reference_link_remove_args(),
        &removed,
        &removed_text,
        write(WorkspaceOperation::RemoveLink {
            link_id: LINK.parse().unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn reference_link_remove_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = reference_link_remove_args();
    assert_refusals(
        "reference_link_remove",
        &args,
        vec![
            (without(&args, "linkId"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "linkId", json!("bad-link")),
                json!({"kind":"invalidArguments"}),
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn served_input_schemas_for_reference_add_and_backlog_close_allow_only_nine_target_variants()
{
    use crate::api_test_harness::{ServedApi, api_config, test_identity};

    let directory = tempfile::tempdir().unwrap();
    let config = api_config(test_identity().build(), directory.path());
    let api = ServedApi::tcp(&config).await;
    let (status, response) = api
        .post_to(
            collaboration_protocol::McpEndpoint::Workspace,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        )
        .await;
    assert!(status.is_success());
    let tools = response
        .pointer("/result/tools")
        .unwrap()
        .as_array()
        .unwrap();
    let schema_for = |name: &str| -> &Value {
        &tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("tool {name} missing from /mcp/workspace tools/list"))["inputSchema"]
    };
    let reference_add_validator =
        jsonschema::validator_for(schema_for("reference_add")).expect("reference_add schema");
    let backlog_close_validator =
        jsonschema::validator_for(schema_for("backlog_close")).expect("backlog_close schema");

    let allowed_kinds = [
        "area",
        "project",
        "initiative",
        "deliverable",
        "issue",
        "thread",
        "post",
        "workLogEntry",
        "backlogItem",
    ];
    let forbidden_kinds = [
        "workspace",
        "reference",
        "link",
        "threadMember",
        "projectRole",
        "deliverableRole",
    ];

    for kind in allowed_kinds {
        let target = json!({"kind":kind,"id":PROJECT});
        let ref_payload = json!({
            "callerSessionId": READER,
            "workspaceId": WORKSPACE,
            "source": {"kind":"deliverable","id":DELIVERABLE},
            "target": target,
            "requestId": REQUEST,
        });
        assert!(
            reference_add_validator.is_valid(&ref_payload),
            "reference_add inputSchema must accept allowed target kind `{kind}`"
        );
        let close_payload = json!({
            "callerSessionId": READER,
            "workspaceId": WORKSPACE,
            "itemId": BACKLOG_ITEM,
            "note": "Closed by linked item",
            "link": target,
            "requestId": REQUEST,
        });
        assert!(
            backlog_close_validator.is_valid(&close_payload),
            "backlog_close inputSchema must accept allowed link kind `{kind}`"
        );
    }

    assert!(
        backlog_close_validator.is_valid(&json!({
            "callerSessionId": READER,
            "workspaceId": WORKSPACE,
            "itemId": BACKLOG_ITEM,
            "note": "Closed without link",
        })),
        "backlog_close inputSchema must accept omitted link"
    );
    assert!(
        backlog_close_validator.is_valid(&json!({
            "callerSessionId": READER,
            "workspaceId": WORKSPACE,
            "itemId": BACKLOG_ITEM,
            "note": "Closed with null link",
            "link": null,
        })),
        "backlog_close inputSchema must accept null link"
    );

    for kind in forbidden_kinds {
        let target = json!({"kind":kind,"id":PROJECT});
        let ref_payload = json!({
            "callerSessionId": READER,
            "workspaceId": WORKSPACE,
            "source": {"kind":"deliverable","id":DELIVERABLE},
            "target": target,
            "requestId": REQUEST,
        });
        assert!(
            !reference_add_validator.is_valid(&ref_payload),
            "reference_add inputSchema must reject forbidden target kind `{kind}`"
        );
        let close_payload = json!({
            "callerSessionId": READER,
            "workspaceId": WORKSPACE,
            "itemId": BACKLOG_ITEM,
            "note": "Closed by forbidden link",
            "link": target,
            "requestId": REQUEST,
        });
        assert!(
            !backlog_close_validator.is_valid(&close_payload),
            "backlog_close inputSchema must reject forbidden link kind `{kind}`"
        );
    }

    api.stop().await;
}
