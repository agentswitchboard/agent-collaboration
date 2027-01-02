//! `thread_create`, `thread_join` and `area_list` over MCP: each is a success only for
//! Central's done answer, and removed or bad input is refused before Central.
use central_tool_port::{CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest};
use serde_json::{Value, json};
use switchboard_workspace_ports::thread_write_tools::{MemberRole, PostText, ResourceName};
use switchboard_workspace_ports::workspace_list_tools::{ListCursor, ListOrder, PageLimit};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done, with, without,
};

const AREA: &str = "019a0000-0000-7000-8000-000000000070";
const THREAD: &str = "019a0000-0000-7000-8000-000000000071";
const REQUEST: &str = "019a0000-0000-7000-8000-000000000072";

fn write(operation: WorkspaceOperation) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: Some(REQUEST.parse().unwrap()),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation,
    })
}

fn create_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,
        "title":"Release 0.2","body":"Opening the thread","requestId":REQUEST})
}

fn join_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"threadId":THREAD,"requestId":REQUEST})
}

fn area_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "cursor":{"order":"oldestFirst"},"limit":20})
}

/// The refusals every thread write shares.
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
            with(args, "actingFor", json!("human:owner")),
            json!({"kind":"removedInput","field":"actingFor"}),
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

#[tokio::test]
async fn thread_create_is_a_success_only_for_central_s_done_answer() {
    assert_success_only_for_done(
        "thread_create",
        create_args(),
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"thread","id":THREAD},"position":4}}),
        &format!("Created: thread {THREAD}\nChange: 4"),
        write(WorkspaceOperation::CreateThread {
            area_id: AREA.parse().unwrap(),
            title: ResourceName::try_from("Release 0.2".to_owned()).unwrap(),
            body: PostText::try_from("Opening the thread".to_owned()).unwrap(),
            addressees: vec![],
        }),
    )
    .await;
}

#[tokio::test]
async fn thread_create_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = create_args();
    let mut cases = write_refusals(&args);
    cases.extend([
        (without(&args, "areaId"), json!({"kind":"invalidArguments"})),
        (without(&args, "title"), json!({"kind":"invalidArguments"})),
        (
            with(&args, "title", json!("")),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(&args, "body", json!("")),
            json!({"kind":"invalidArguments"}),
        ),
    ]);
    assert_refused_before_central("thread_create", cases).await;
}

#[tokio::test]
async fn thread_join_joins_as_a_participant_unless_asked_to_observe() {
    let done = json!({"kind":"done","answer":{"kind":"updated",
        "item":{"kind":"thread","id":THREAD},"position":6}});
    let text = format!("Updated: thread {THREAD}\nChange: 6");
    let join = |role| {
        write(WorkspaceOperation::JoinThread {
            thread_id: THREAD.parse().unwrap(),
            role,
        })
    };
    assert_success_only_for_done(
        "thread_join",
        join_args(),
        &done,
        &text,
        join(MemberRole::Participant),
    )
    .await;
    assert_success_only_for_done(
        "thread_join",
        with(&join_args(), "role", json!("observer")),
        &done,
        &text,
        join(MemberRole::Observer),
    )
    .await;
}

#[tokio::test]
async fn thread_join_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = join_args();
    let mut cases = write_refusals(&args);
    cases.push((
        with(&args, "role", json!("owner")),
        json!({"kind":"invalidArguments"}),
    ));
    assert_refused_before_central("thread_join", cases).await;
}

#[tokio::test]
async fn area_create_is_a_success_only_for_central_s_done_answer() {
    use switchboard_workspace_ports::workspace_write_tools::Description;

    assert_success_only_for_done(
        "area_create",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
            "name":"Releases","description":"Release coordination","requestId":REQUEST}),
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"area","id":AREA},"position":4}}),
        &format!("Created: area {AREA}\nChange: 4"),
        write(WorkspaceOperation::CreateArea {
            name: ResourceName::try_from("Releases".to_owned()).unwrap(),
            description: Description::try_from("Release coordination".to_owned()).unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn area_create_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "name":"Releases","description":"Release coordination","requestId":REQUEST});
    assert_refused_before_central(
        "area_create",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "actingFor", json!("human:owner")),
                json!({"kind":"removedInput","field":"actingFor"}),
            ),
            (without(&args, "name"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "name", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "description", json!("   ")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "requestId", json!("not-a-uuid")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn project_create_is_a_success_only_for_central_s_done_answer() {
    use switchboard_workspace_ports::workspace_write_tools::{ActorRef, Description};

    assert_success_only_for_done(
        "project_create",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,
            "title":"Release 0.2","description":"Release milestone","lead":{"kind":"me"},"requestId":REQUEST}),
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"project","id":THREAD},"position":7}}),
        &format!("Created: project {THREAD}\nChange: 7"),
        write(WorkspaceOperation::CreateProject {
            area_id: AREA.parse().unwrap(),
            title: ResourceName::try_from("Release 0.2".to_owned()).unwrap(),
            description: Description::try_from("Release milestone".to_owned()).unwrap(),
            lead: Some(ActorRef::Me),
        }),
    )
    .await;
}

#[tokio::test]
async fn project_create_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,
        "title":"Release 0.2","description":"Release milestone","requestId":REQUEST});
    assert_refused_before_central(
        "project_create",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "actingFor", json!("human:owner")),
                json!({"kind":"removedInput","field":"actingFor"}),
            ),
            (without(&args, "areaId"), json!({"kind":"invalidArguments"})),
            (without(&args, "title"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "title", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "description", json!("   ")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "requestId", json!("not-a-uuid")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn area_list_is_a_success_only_for_central_s_done_answer() {
    let page = json!({"kind":"done","answer":{"kind":"page","items":[{"kind":"area","item":{
        "areaId":AREA,"workspaceId":WORKSPACE,"name":"Releases",
        "description":"Release coordination","state":"archived"}}],"nextCursor":null}});
    assert_success_only_for_done(
        "area_list",
        with(&area_args(), "includeArchived", json!(true)),
        &page,
        &format!(
            "Items on this page: 1\n\nArea: Releases\nState: archived\nArea ID: {AREA}\nDescription: Release coordination\n\nNo more items"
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
    )
    .await;
}

#[tokio::test]
async fn area_list_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = area_args();
    assert_refused_before_central(
        "area_list",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "rangeTop", json!(9)),
                json!({"kind":"removedInput","field":"rangeTop"}),
            ),
            (
                without(&args, "workspaceId"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn project_list_is_a_success_only_for_central_s_done_answer() {
    let page = json!({"kind":"done","answer":{"kind":"page","items":[{"kind":"project","item":{
        "projectId":THREAD,"areaId":AREA,"title":"Release 0.2","description":"Ship it",
        "status":"open","lead":REQUEST}}],"nextCursor":null}});
    assert_success_only_for_done(
        "project_list",
        with(&area_args(), "areaId", json!(AREA)),
        &page,
        &format!(
            "Items on this page: 1\n\nProject: Release 0.2\nStatus: open\nProject ID: {THREAD}\nArea ID: {AREA}\nLead: {REQUEST}\nDescription: Ship it\n\nNo more items"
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
    )
    .await;
}

#[tokio::test]
async fn project_list_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = with(&area_args(), "areaId", json!(AREA));
    assert_refused_before_central(
        "project_list",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "rangeTop", json!(9)),
                json!({"kind":"removedInput","field":"rangeTop"}),
            ),
            (
                without(&args, "workspaceId"),
                json!({"kind":"invalidArguments"}),
            ),
            (without(&args, "areaId"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "areaId", json!("bad")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "limit", json!(0)),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}

fn trail_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"projectId":AREA,
        "category":"decisionAgent","body":"Chose the outbox","tags":["decision"],
        "supersedes":THREAD,"requestId":REQUEST})
}

#[tokio::test]
async fn work_trail_add_is_a_success_only_for_central_s_done_answer() {
    use switchboard_workspace_ports::work_trail_write_tools::{
        TrailTag, TrailText, WorkLogCategory,
    };
    assert_success_only_for_done(
        "work_trail_add",
        trail_args(),
        &json!({"kind":"done","answer":{"kind":"created",
            "item":{"kind":"workLogEntry","id":THREAD},"position":9}}),
        &format!("Created: workLogEntry {THREAD}\nChange: 9"),
        write(WorkspaceOperation::WorkLogAdd {
            project_id: AREA.parse().unwrap(),
            body: TrailText::try_from("Chose the outbox".to_owned()).unwrap(),
            tags: vec![TrailTag::try_from("decision".to_owned()).unwrap()],
            category: WorkLogCategory::DecisionAgent,
            supersedes: Some(THREAD.parse().unwrap()),
            deliverable_id: None,
        }),
    )
    .await;
}

#[tokio::test]
async fn work_trail_add_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = trail_args();
    assert_refused_before_central(
        "work_trail_add",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "actingFor", json!("human:owner")),
                json!({"kind":"removedInput","field":"actingFor"}),
            ),
            (
                without(&args, "category"),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "category", json!("decision")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "redacted", json!(true)),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "body", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "callerSessionId", json!("someone-else")),
                json!({"kind":"caller","reason":"unknownSession"}),
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn inbox_fetch_is_a_success_only_for_central_s_done_answer() {
    use switchboard_workspace_ports::inbox_tools::{ChangePosition, PageLimit};
    assert_success_only_for_done(
        "inbox_fetch",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"after":4,"limit":20}),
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
    )
    .await;
}

#[tokio::test]
async fn inbox_acknowledge_is_a_success_only_for_central_s_done_answer() {
    use switchboard_workspace_ports::inbox_tools::{ChangePosition, ReadScope};
    assert_success_only_for_done(
        "inbox_acknowledge",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
            "scope":{"kind":"thread","thread_id":THREAD},"through":7,"requestId":REQUEST}),
        &json!({"kind":"done","answer":{"kind":"marked",
            "scope":{"kind":"thread","thread_id":THREAD},"through":7}}),
        &format!("Marked read: thread {THREAD} through change 7"),
        write(WorkspaceOperation::MarkRead {
            scope: ReadScope::Thread {
                thread_id: THREAD.parse().unwrap(),
            },
            through: ChangePosition::try_from(7).unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn the_inbox_tools_refuse_an_area_or_project_scope_by_name_before_central() {
    let fetch = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"limit":20});
    let acknowledge = json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "scope":{"kind":"inbox"},"through":7,"requestId":REQUEST});
    for (tool, args) in [("inbox_fetch", fetch), ("inbox_acknowledge", acknowledge)] {
        assert_refused_before_central(
            tool,
            vec![
                (
                    with(&args, "areaId", json!(AREA)),
                    json!({"kind":"removedInput","field":"inboxScope"}),
                ),
                (
                    with(&args, "projectId", json!(AREA)),
                    json!({"kind":"removedInput","field":"inboxScope"}),
                ),
                (
                    with(&args, "protocolVersion", json!(1)),
                    json!({"kind":"removedInput","field":"protocolVersion"}),
                ),
                (
                    with(&args, "callerSessionId", json!("someone-else")),
                    json!({"kind":"caller","reason":"unknownSession"}),
                ),
            ],
        )
        .await;
    }
    assert_refused_before_central(
        "inbox_acknowledge",
        vec![(
            json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
                "scope":{"kind":"area","areaId":AREA},"through":7}),
            json!({"kind":"invalidArguments"}),
        )],
    )
    .await;
}

#[tokio::test]
async fn inbox_fetch_with_a_thread_id_reads_that_one_thread_s_inbox() {
    use switchboard_workspace_ports::inbox_tools::PageLimit;
    assert_success_only_for_done(
        "inbox_fetch",
        json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"threadId":THREAD,"limit":5}),
        &json!({"kind":"done","answer":{"kind":"inbox","entries":[],
            "nextAfterPosition":null,"readThrough":9}}),
        "Unread changes on this page: 0\n\nYou have read through change 9\n\nNo more unread changes",
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            operation: WorkspaceOperation::Inbox {
                thread_id: Some(THREAD.parse().unwrap()),
                after: None,
                limit: PageLimit::try_from(5).unwrap(),
            },
        }),
    )
    .await;
}
