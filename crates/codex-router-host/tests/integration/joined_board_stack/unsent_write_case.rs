//! A post kept in the outbox while Central is unreachable never leaves this Mac; after 15
//! minutes its status is ended unsent and the author's pending list keeps it, without its text.
use std::time::Duration;

use collaboration_client::{
    central_tool_port::{PendingPostState, RequestEndReason, RequestStatus},
    switchboard_workspace_ports::link_tool_result::{LinkToolResult, OwnPendingPosts},
};
use serde_json::json;

use super::stack_fixture::{AUTHOR, JoinedBoardStack, request};

const CASE: u8 = 0x23;

#[tokio::test]
async fn a_post_that_cannot_leave_this_mac_ends_unsent_after_fifteen_minutes() {
    // Arrange
    let mut stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();
    let post_request = request(CASE, 9);
    let posted = stack
        .client
        .thread_post(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "threadId":thread,"body":"Never reaches Central","addressees":[],
                "requestId":post_request}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        matches!(posted.result, LinkToolResult::InOutbox { .. }),
        "{posted:?}"
    );
    stack.stop_central().await;

    // Act: the mark and the whole write window pass with Central gone.
    stack.clock.advance(Duration::from_secs(16 * 60)).unwrap();
    let report = stack.next_ending().await;
    let ended = stack
        .client
        .request_status(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "requestId":post_request}))
            .unwrap(),
        )
        .await
        .unwrap();
    let posts = stack
        .client
        .post_list(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "scope":{"kind":"thread","threadId":thread},
                "cursor":{"order":"oldestFirst","position":null},"limit":20}))
            .unwrap(),
        )
        .await
        .unwrap();

    // Assert
    assert_eq!(report.ended.len(), 1, "{report:?}");
    let LinkToolResult::Status { status, .. } = &ended.result else {
        panic!("request_status answered no status: {ended:?}");
    };
    assert_eq!(
        status,
        &RequestStatus::Ended {
            reason: RequestEndReason::NotSentWithin15Minutes
        }
    );
    assert!(ended.text.contains("ended"), "{}", ended.text);
    let Some(OwnPendingPosts::Listed { posts: pending }) = &posts.own_pending_posts else {
        panic!("the author's pending posts are not listed: {posts:?}");
    };
    let states: Vec<_> = pending.iter().map(|post| post.state.clone()).collect();
    assert_eq!(
        states,
        vec![PendingPostState::Ended {
            reason: RequestEndReason::NotSentWithin15Minutes
        }],
        "the ended post keeps its reason and loses its text"
    );
    stack.close().await;
}
