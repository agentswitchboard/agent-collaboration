//! `thread post` and `request status`: the caller's own writes, through the real binary over a
//! served socket.
use std::{os::unix::fs::PermissionsExt, sync::Arc};

use collaboration_client::central_tool_port::{
    CentralToolPayload, RemovedField, RequestScope, RequestStatus, WorkspaceOperation,
    WorkspaceRequest,
};
use collaboration_client::switchboard_coordination_ports::message_tools::SessionRef;
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use collaboration_client::switchboard_workspace_ports::thread_write_tools::{Addressee, PostText};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture, FakeCentralToolPort, RecordedStatusRead,
    collaboration_application::{
        link_tool_operations::LinkToolOperations, message_operations::V0MessageAdmission,
    },
};
use serde_json::{Value, json};

use super::served_link_commands::{
    ITEM, MACHINE, OneKnownSession, READER, WORKSPACE, assert_command_contract, run_cli,
};

const REQUEST: &str = "019a0000-0000-7000-8000-000000000096";
const ACTOR: &str = "019a0000-0000-7000-8000-000000000097";

#[tokio::test]
async fn cli_thread_post_sends_the_body_and_addressees_under_the_given_request_id() {
    let done = json!({"kind":"done","answer":{"kind":"created",
        "item":{"kind":"post","id":ITEM},"position":7}});
    let addressee = format!(r#"{{"kind":"actor","actorIdentityId":"{ACTOR}"}}"#);
    assert_command_contract(
        &[
            "thread",
            "post",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--body",
            "Ready for review",
            "--addressee",
            &addressee,
            "--request-id",
            REQUEST,
        ],
        &done,
        &format!("Created: post {ITEM}\nChange: 7"),
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(REQUEST.parse().unwrap()),
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            operation: WorkspaceOperation::ThreadPost {
                thread_id: ITEM.parse().unwrap(),
                body: PostText::try_from("Ready for review".to_owned()).unwrap(),
                addressees: vec![Addressee::Actor {
                    actor_identity_id: ACTOR.parse().unwrap(),
                }],
            },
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
async fn cli_request_status_reads_its_workspace_requires_one_and_exits_three_only_when_unreadable()
{
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let port = Arc::new(FakeCentralToolPort::default().with_statuses([
        Ok(RequestStatus::NotFound),
        Ok(RequestStatus::StatusUnavailable),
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

    // Act
    let in_workspace = run_cli(
        path,
        READER,
        &[
            "request",
            "status",
            REQUEST,
            "--workspace-id",
            WORKSPACE,
            "--json",
        ],
    )
    .await;
    let unavailable = run_cli(
        path,
        READER,
        &["request", "status", REQUEST, "--workspace-id", WORKSPACE],
    )
    .await;
    let without_workspace = run_cli(path, READER, &["request", "status", REQUEST, "--json"]).await;
    let removed = run_cli(
        path,
        READER,
        &[
            "request",
            "status",
            REQUEST,
            "--protocol-version",
            "1",
            "--json",
        ],
    )
    .await;

    // Assert
    assert_eq!(in_workspace.0, Some(0), "a status that was read exits 0");
    let in_workspace: Value = serde_json::from_slice(&in_workspace.1).unwrap();
    assert_eq!(
        in_workspace["result"],
        json!({"state":"status","requestId":REQUEST,"status":{"state":"notFound"}})
    );
    assert_eq!(unavailable.0, Some(3), "an unreadable status exits 3");
    assert!(
        String::from_utf8(unavailable.1)
            .unwrap()
            .starts_with("Status unavailable:"),
    );
    assert_eq!(
        without_workspace.0,
        Some(2),
        "a missing workspace is a usage error"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&without_workspace.1).unwrap()["error"]["kind"],
        json!("invalidField")
    );
    assert_eq!(removed.0, Some(3));
    assert_eq!(
        serde_json::from_slice::<Value>(&removed.1).unwrap(),
        serde_json::to_value(LinkToolOutput::removed_input(RemovedField::ProtocolVersion)).unwrap()
    );
    let caller = SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: READER.parse().unwrap(),
    };
    assert_eq!(
        port.status_reads(),
        vec![
            RecordedStatusRead {
                caller: caller.clone(),
                request_id: REQUEST.parse().unwrap(),
                scope: RequestScope::Workspace(WORKSPACE.parse().unwrap()),
            },
            RecordedStatusRead {
                caller,
                request_id: REQUEST.parse().unwrap(),
                scope: RequestScope::Workspace(WORKSPACE.parse().unwrap()),
            },
        ],
        "a missing workspace and the removed flag read nothing"
    );
    api.stop().await.unwrap();
}
