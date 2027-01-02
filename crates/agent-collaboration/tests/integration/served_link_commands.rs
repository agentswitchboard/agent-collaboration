//! The board tools' command-line forms, through the real binary over a served socket.
use std::{
    future::{Future, ready},
    os::unix::fs::PermissionsExt,
    path::Path,
    pin::Pin,
    sync::Arc,
};

use collaboration_client::central_tool_port::{
    CentralSubmission, CentralToolPayload, ItemRef, ListQuery, RemovedField, WorkspaceOperation,
    WorkspaceRequest,
};
use collaboration_client::switchboard_coordination_ports::message_tools::{SessionId, SessionRef};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use collaboration_client::switchboard_workspace_ports::thread_write_tools::PostText;
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    ChangePosition, ListCursor, ListOrder, PageLimit, PostScope, SearchQuery, TrailTag,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture, FakeCentralToolPort, ScriptedCentralOutcome,
    collaboration_application::{
        link_tool_operations::LinkToolOperations,
        message_operations::{MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission},
    },
};
use serde_json::{Value, json};

pub(super) const MACHINE: &str = "019a0000-0000-7000-8000-000000000091";
pub(super) const WORKSPACE: &str = "019a0000-0000-7000-8000-000000000092";
pub(super) const ITEM: &str = "019a0000-0000-7000-8000-000000000093";
const OTHER: &str = "019a0000-0000-7000-8000-000000000094";
pub(super) const READER: &str = "board-reader";

pub(super) struct OneKnownSession;

impl MessageSessionDirectory for OneKnownSession {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(if session_id.as_str() == READER {
            MessageSessionPresence::KnownOnce
        } else {
            MessageSessionPresence::UnknownSession
        }))
    }
}

#[expect(clippy::unwrap_used, reason = "the CLI fixture must execute")]
pub(super) async fn run_cli(
    directory: &Path,
    caller: &str,
    arguments: &[&str],
) -> (Option<i32>, Vec<u8>) {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .arg("--service-directory")
        .arg(directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env("CLAUDE_CODE_SESSION_ID", caller)
        .output()
        .await
        .unwrap();
    (output.status.code(), output.stdout)
}

#[expect(
    clippy::unwrap_used,
    reason = "each sample is a literal of Central's schema"
)]
fn central_answer(result: &Value) -> CentralSubmission {
    CentralSubmission::Answered(
        serde_json::from_value(json!({"kind":"workspace","reply":{"result":result,"actors":[]}}))
            .unwrap(),
    )
}

pub(super) fn answered(result: &Value) -> ScriptedCentralOutcome {
    Ok(central_answer(result))
}

/// One command's contract: plain text and `--json` exit 0 on Central's done answer, a refusal
/// by Central exits 3 with the same typed output, an unknown caller exits 3 before Central, and
/// every call sends `payload` for the admitted caller.
#[expect(clippy::unwrap_used, reason = "the served fixture must start")]
pub(super) async fn assert_command_contract(
    command: &[&str],
    done: &Value,
    done_text: &str,
    payload: CentralToolPayload,
    removed_flags: &[(&str, RemovedField)],
) {
    // Arrange
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let refused = json!({"kind":"refused","answer":{"kind":"workspaceNotAllowed"}});
    let port = Arc::new(FakeCentralToolPort::answering([
        answered(done),
        answered(done),
        answered(&refused),
    ]));
    let link_tools = LinkToolOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        port.clone(),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );
    let application = ApplicationFixture::new(
        "00000000-0000-4000-8000-000000000321",
        "00000000-0000-4000-8000-000000000322",
    )
    .unwrap()
    .build()
    .with_link_tools(link_tools);
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();
    let path = directory.path();
    let json_command = [command, &["--json"]].concat();

    // Act
    let text = run_cli(path, READER, command).await;
    let done_json = run_cli(path, READER, &json_command).await;
    let refused_json = run_cli(path, READER, &json_command).await;
    let unknown = run_cli(path, "someone-else", &json_command).await;
    let mut removed = Vec::new();
    for (flag, _) in removed_flags {
        removed.push(run_cli(path, READER, &[command, &[flag, "--json"]].concat()).await);
    }
    let removed_text = match removed_flags.first() {
        Some((flag, _)) => Some(run_cli(path, READER, &[command, &[flag]].concat()).await),
        None => None,
    };

    // Assert
    assert_eq!(text.0, Some(0), "{command:?}");
    assert_eq!(String::from_utf8(text.1).unwrap(), format!("{done_text}\n"));
    assert_eq!(done_json.0, Some(0), "{command:?}");
    let schemas = collaboration_client::protocol::protocol_type_schemas().unwrap();
    let done_json: Value = serde_json::from_slice(&done_json.1).unwrap();
    assert!(
        schemas
            .get("LinkToolOutput")
            .is_some_and(|schema| jsonschema::is_valid(schema, &done_json)),
        "{done_json}"
    );
    assert_eq!(done_json.get("text"), Some(&json!(done_text)));
    assert_eq!(refused_json.0, Some(3), "{command:?}");
    let refused_json: LinkToolOutput = serde_json::from_slice(&refused_json.1).unwrap();
    assert_eq!(
        serde_json::to_value(&refused_json.result).unwrap(),
        json!({"state":"answered","reply":{"kind":"workspace","reply":{"result":refused,"actors":[]}}})
    );
    assert_eq!(unknown.0, Some(3), "{command:?}");
    let unknown: LinkToolOutput = serde_json::from_slice(&unknown.1).unwrap();
    assert_eq!(
        serde_json::to_value(&unknown.result).unwrap(),
        json!({"state":"refused","code":{"kind":"caller","reason":"unknownSession"}})
    );
    for ((flag, field), (code, stdout)) in removed_flags.iter().zip(removed) {
        assert_eq!(code, Some(3), "{command:?} {flag}");
        assert_eq!(
            serde_json::from_slice::<Value>(&stdout).unwrap(),
            serde_json::to_value(LinkToolOutput::removed_input(*field)).unwrap(),
            "{command:?} {flag} answers as the tool does"
        );
    }
    if let (Some((flag, field)), Some((code, stdout))) = (removed_flags.first(), removed_text) {
        assert_eq!(code, Some(3), "{command:?} {flag}");
        assert_eq!(
            String::from_utf8(stdout).unwrap(),
            format!("{}\n", LinkToolOutput::removed_input(*field).text)
        );
    }
    // Only the three admitted calls above reached the port: no removed flag sent anything.
    let caller = SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: READER.parse().unwrap(),
    };
    assert_eq!(port.submitted(), vec![(caller, payload); 3], "{command:?}");
    api.stop().await.unwrap();
}

#[expect(clippy::unwrap_used, reason = "the IDs are literals")]
fn show(item: ItemRef) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: None,
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation: WorkspaceOperation::Show { item },
    })
}

#[tokio::test]
async fn cli_project_show_prints_the_project_and_exits_three_unless_central_answered() {
    let done = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"project","item":{
        "projectId":ITEM,"areaId":OTHER,"title":"Router release","description":"Ship it",
        "status":"closed","lead":OTHER}}}});
    assert_command_contract(
        &["project", "show", "--workspace-id", WORKSPACE, ITEM],
        &done,
        &format!(
            "Project: Router release\nStatus: closed\nProject ID: {ITEM}\nArea ID: {OTHER}\nLead: Unknown actor\nDescription: Ship it"
        ),
        show(ItemRef::Project(ITEM.parse().unwrap())),
        &[("--protocol-version", RemovedField::ProtocolVersion)]
    )
    .await;
}

#[tokio::test]
async fn cli_post_show_prints_the_post_and_exits_three_unless_central_answered() {
    let done = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"post","item":{
        "postId":ITEM,"threadId":OTHER,"author":OTHER,"body":"Merged","addressees":[]}}}});
    assert_command_contract(
        &["post", "show", "--workspace-id", WORKSPACE, ITEM],
        &done,
        &format!("Post ID: {ITEM}\nThread ID: {OTHER}\nAuthor: Unknown actor\nText: Merged"),
        show(ItemRef::Post(ITEM.parse().unwrap())),
        &[("--protocol-version", RemovedField::ProtocolVersion)],
    )
    .await;
}

#[expect(clippy::unwrap_used, reason = "the IDs and limit are literals")]
fn list(query: ListQuery, order: ListOrder, limit: u16) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: None,
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation: WorkspaceOperation::List {
            query,
            cursor: ListCursor::start(order),
            limit: PageLimit::try_from(limit).unwrap(),
        },
    })
}

const EMPTY_PAGE_TEXT: &str = "Items on this page: 0\n\nNo more items";

fn empty_page() -> Value {
    json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}})
}

#[tokio::test]
async fn cli_thread_list_sends_the_area_follow_filter_and_page() {
    assert_command_contract(
        &[
            "thread",
            "list",
            "--workspace-id",
            WORKSPACE,
            "--area-id",
            OTHER,
            "--followed-only",
            "--order",
            "oldest-first",
            "--limit",
            "7",
        ],
        &empty_page(),
        EMPTY_PAGE_TEXT,
        list(
            ListQuery::Threads {
                area_id: Some(OTHER.parse().unwrap()),
                followed_only: true,
            },
            ListOrder::OldestFirst,
            7,
        ),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_post_list_sends_the_thread_scope_and_continues_past_a_position() {
    let continued = |payload: CentralToolPayload| match payload {
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id,
            workspace_id,
            operation:
                WorkspaceOperation::List {
                    query,
                    cursor,
                    limit,
                },
        }) => CentralToolPayload::Workspace(WorkspaceRequest {
            request_id,
            workspace_id,
            operation: WorkspaceOperation::List {
                query,
                cursor: cursor.continue_past(ChangePosition::try_from(41).unwrap()),
                limit,
            },
        }),
        other => other,
    };
    assert_command_contract(
        &[
            "post",
            "list",
            "--workspace-id",
            WORKSPACE,
            "--thread-id",
            ITEM,
            "--position",
            "41",
            "--limit",
            "3",
        ],
        &empty_page(),
        EMPTY_PAGE_TEXT,
        continued(list(
            ListQuery::Posts {
                scope: PostScope::Thread {
                    thread_id: ITEM.parse().unwrap(),
                },
            },
            ListOrder::NewestFirst,
            3,
        )),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
            ("--project-id", RemovedField::ProjectPostScope),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_post_search_sends_the_text_in_the_workspace_scope() {
    assert_command_contract(
        &[
            "post",
            "search",
            "--workspace-id",
            WORKSPACE,
            "--text",
            "release notes",
            "--limit",
            "5",
        ],
        &empty_page(),
        EMPTY_PAGE_TEXT,
        list(
            ListQuery::SearchPosts {
                scope: PostScope::Workspace,
                text: SearchQuery::try_from("release notes".to_owned()).unwrap(),
            },
            ListOrder::NewestFirst,
            5,
        ),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
            ("--project-id", RemovedField::ProjectPostScope),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_work_trail_show_sends_every_tag_for_the_project() {
    let tag = |tag: &str| TrailTag::try_from(tag.to_owned()).unwrap();
    assert_command_contract(
        &[
            "work-trail",
            "show",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--tag",
            "decision",
            "--tag",
            "release",
            "--limit",
            "4",
        ],
        &empty_page(),
        EMPTY_PAGE_TEXT,
        list(
            ListQuery::WorkLog {
                project_id: ITEM.parse().unwrap(),
                tags: vec![tag("decision"), tag("release")],
            },
            ListOrder::NewestFirst,
            4,
        ),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
        ],
    )
    .await;
}

const REQUEST: &str = "019a0000-0000-7000-8000-000000000095";

#[expect(clippy::unwrap_used, reason = "the IDs are literals")]
fn thread_write(operation: WorkspaceOperation) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: Some(REQUEST.parse().unwrap()),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation,
    })
}

fn updated_thread() -> (Value, String) {
    (
        json!({"kind":"done","answer":{"kind":"updated",
            "item":{"kind":"thread","id":ITEM},"position":6}}),
        format!("Updated: thread {ITEM}\nChange: 6"),
    )
}

#[tokio::test]
async fn cli_thread_resolve_sends_the_reason_as_closing_post_under_the_given_request_id() {
    let (done, text) = updated_thread();
    assert_command_contract(
        &[
            "thread",
            "resolve",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--reason",
            "Shipped",
            "--request-id",
            REQUEST,
        ],
        &done,
        &text,
        thread_write(WorkspaceOperation::ResolveThread {
            thread_id: ITEM.parse().unwrap(),
            closing_post: Some(PostText::try_from("Shipped".to_owned()).unwrap()),
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--project-id", RemovedField::ProjectQualifier),
            ("--project", RemovedField::ProjectQualifier),
            ("--acting-for", RemovedField::ActingFor),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_thread_leave_sends_one_leave_under_the_given_request_id() {
    let (done, text) = updated_thread();
    assert_command_contract(
        &[
            "thread",
            "leave",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &done,
        &text,
        thread_write(WorkspaceOperation::LeaveThread {
            thread_id: ITEM.parse().unwrap(),
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--project-id", RemovedField::ProjectQualifier),
            ("--project", RemovedField::ProjectQualifier),
            ("--after-leave", RemovedField::AfterLeave),
            ("--to", RemovedField::AfterLeave),
            ("--resolve", RemovedField::AfterLeave),
        ],
    )
    .await;
}

#[tokio::test]
async fn cli_workspace_list_sends_the_directory_list_with_no_workspace() {
    assert_command_contract(
        &["workspace", "list", "--include-archived", "--limit", "9"],
        &empty_page(),
        EMPTY_PAGE_TEXT,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: None,
            workspace_id: None,
            operation: WorkspaceOperation::List {
                query: ListQuery::Workspaces {
                    include_archived: true,
                },
                cursor: ListCursor::start(ListOrder::NewestFirst),
                limit: PageLimit::try_from(9).unwrap(),
            },
        }),
        &[
            ("--protocol-version", RemovedField::ProtocolVersion),
            ("--range-top", RemovedField::RangeTop),
        ],
    )
    .await;
}

#[path = "board/served_board_reads.rs"]
mod board_reads;
