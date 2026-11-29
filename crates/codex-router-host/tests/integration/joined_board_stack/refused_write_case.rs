//! A post to a thread Central has resolved leaves this Mac at the mark and is refused there;
//! its status carries Central's own reason.
use collaboration_client::{
    central_tool_port::{MessageWriteRefusal, RefusalReason, RequestStatus},
    switchboard_workspace_ports::link_tool_result::LinkToolResult,
};
use runtime_primitives::SyncTime;
use serde_json::json;

use super::stack_fixture::{AUTHOR, JoinedBoardStack, request};

const CASE: u8 = 0x24;

#[tokio::test]
async fn a_post_to_a_resolved_thread_reads_as_refused_with_central_s_reason() {
    // Arrange
    let mut stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();
    let post_request = request(CASE, 9);
    let resolved = stack
        .client
        .thread_resolve(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "threadId":thread,"reason":"Released","requestId":request(CASE, 8)}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(resolved.result.succeeded(), "{resolved:?}");
    let posted = stack
        .client
        .thread_post(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "threadId":thread,"body":"Too late","addressees":[],"requestId":post_request}))
            .unwrap(),
        )
        .await
        .unwrap();
    let LinkToolResult::InOutbox { flush_at, .. } = posted.result else {
        panic!("the post was not kept in the outbox: {posted:?}");
    };

    // Act
    let report = stack
        .flush_at(SyncTime::from_unix_millis(flush_at.timestamp_millis()))
        .await;
    let refused = stack
        .client
        .request_status(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "requestId":post_request}))
            .unwrap(),
        )
        .await
        .unwrap();

    // Assert
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    let LinkToolResult::Status { status, .. } = &refused.result else {
        panic!("request_status answered no status: {refused:?}");
    };
    let RequestStatus::Refused {
        reason: MessageWriteRefusal::CentralWorkspace(RefusalReason::ThreadResolved { .. }),
    } = status
    else {
        panic!("the post was not refused for the resolved thread: {status:?}");
    };
    assert!(refused.text.contains("resolved"), "{}", refused.text);
    stack.close().await;
}
