//! `thread_post` and `request_status` over MCP: a post waiting in the outbox is a success, a
//! status read that found where the write stands is a success, and removed or bad input is
//! refused before anything is sent or read.
use std::sync::Arc;

use collaboration_protocol::central_tool_port::{
    CentralSubmission, CentralToolPayload, RequestScope, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_protocol::link_tool_result::LinkRefusal;
use collaboration_protocol::outgoing_write_tools::RequestStatus;
use collaboration_protocol::thread_write_tools::PostText;
use collaboration_service::{FakeCentralToolPort, RecordedStatusRead};
use serde_json::{Value, json};

use super::test_fixture::{
    READER, WORKSPACE, admitted_reader, assert_refused_before_central, serve, text_of, with,
    without,
};

const THREAD: &str = "019a0000-0000-7000-8000-00000000006e";
const REQUEST: &str = "019a0000-0000-7000-8000-00000000006f";

fn post_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"threadId":THREAD,
        "body":"Ready for review","requestId":REQUEST})
}

fn status_args() -> Value {
    json!({"callerSessionId":READER,"requestId":REQUEST,"workspaceId":WORKSPACE})
}

#[tokio::test]
async fn thread_post_in_the_outbox_is_a_success_and_a_link_refusal_is_a_tool_error() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::answering([
        Ok(CentralSubmission::InOutbox {
            request_id: REQUEST.parse().unwrap(),
            flush_at: "2026-11-28T12:01:00Z".parse().unwrap(),
        }),
        Err(LinkRefusal::RequestIdConflict),
    ]));
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;

    // Act
    let kept = served.call_tool("thread_post", post_args()).await;
    let conflict = served.call_tool("thread_post", post_args()).await;

    // Assert
    let kept_text = format!(
        "In outbox as request {REQUEST}; it leaves this Mac at 2026-11-28T12:01:00+00:00. Check it with request_status."
    );
    assert_ne!(kept.is_error, Some(true), "{kept:?}");
    assert_eq!(
        kept.structured_content,
        Some(json!({"result":{"state":"inOutbox","requestId":REQUEST,
            "flushAt":"2026-11-28T12:01:00Z"},"text":kept_text}))
    );
    assert_eq!(text_of(&kept), kept_text);
    assert_eq!(conflict.is_error, Some(true));
    assert_eq!(
        conflict.structured_content.unwrap()["result"],
        json!({"state":"refused","code":{"kind":"requestIdConflict"}})
    );
    let post = CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: Some(REQUEST.parse().unwrap()),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation: WorkspaceOperation::ThreadPost {
            thread_id: THREAD.parse().unwrap(),
            body: PostText::try_from("Ready for review".to_owned()).unwrap(),
            addressees: vec![],
        },
    });
    assert_eq!(port.submitted(), vec![(admitted_reader(), post); 2]);
    served.stop().await;
}

#[tokio::test]
async fn thread_post_refuses_removed_invalid_and_unadmitted_input_before_central() {
    let args = post_args();
    assert_refused_before_central(
        "thread_post",
        vec![
            (
                with(&args, "protocolVersion", json!(1)),
                json!({"kind":"removedInput","field":"protocolVersion"}),
            ),
            (
                with(&args, "projectId", json!(THREAD)),
                json!({"kind":"removedInput","field":"projectQualifier"}),
            ),
            (
                with(&args, "project", json!("router")),
                json!({"kind":"removedInput","field":"projectQualifier"}),
            ),
            (
                with(&args, "actingFor", json!("human:owner")),
                json!({"kind":"removedInput","field":"actingFor"}),
            ),
            (without(&args, "body"), json!({"kind":"invalidArguments"})),
            (
                with(&args, "body", json!("")),
                json!({"kind":"invalidArguments"}),
            ),
            (
                with(&args, "addressees", json!([{"kind":"everyone"}])),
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
async fn request_status_that_found_the_write_is_a_success_and_an_unreadable_one_is_not() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default().with_statuses([
        Ok(RequestStatus::NotFound),
        Ok(RequestStatus::StatusUnavailable),
    ]));
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;

    // Act
    let not_found = served.call_tool("request_status", status_args()).await;
    let unavailable = served
        .call_tool("request_status", without(&status_args(), "workspaceId"))
        .await;

    // Assert
    assert_ne!(not_found.is_error, Some(true), "{not_found:?}");
    assert_eq!(
        not_found.structured_content.clone().unwrap()["result"],
        json!({"state":"status","requestId":REQUEST,"status":{"state":"notFound"}})
    );
    assert_eq!(unavailable.is_error, Some(true), "{unavailable:?}");
    assert_eq!(
        unavailable.structured_content.clone().unwrap()["result"],
        json!({"state":"status","requestId":REQUEST,"status":{"state":"statusUnavailable"}})
    );
    assert_ne!(text_of(&not_found), text_of(&unavailable));
    assert_eq!(
        port.status_reads(),
        vec![
            RecordedStatusRead {
                caller: admitted_reader(),
                request_id: REQUEST.parse().unwrap(),
                scope: RequestScope::Workspace(WORKSPACE.parse().unwrap()),
            },
            RecordedStatusRead {
                caller: admitted_reader(),
                request_id: REQUEST.parse().unwrap(),
                scope: RequestScope::Organization,
            },
        ]
    );
    served.stop().await;
}

#[tokio::test]
async fn request_status_refuses_removed_invalid_and_unadmitted_input_before_any_read() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;
    let args = status_args();
    let cases = [
        (
            with(&args, "protocolVersion", json!(1)),
            json!({"kind":"removedInput","field":"protocolVersion"}),
        ),
        (
            with(&args, "actingFor", json!("human:owner")),
            json!({"kind":"removedInput","field":"actingFor"}),
        ),
        (
            without(&args, "requestId"),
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
    ];

    for (input, code) in cases {
        // Act
        let result = served.call_tool("request_status", input).await;

        // Assert
        assert_eq!(result.is_error, Some(true), "{code}");
        assert_eq!(
            result.structured_content.unwrap()["result"],
            json!({"state":"refused","code":code})
        );
    }
    assert!(
        port.status_reads().is_empty(),
        "no refused input reads a status"
    );
    served.stop().await;
}
