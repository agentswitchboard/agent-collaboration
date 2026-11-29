//! DEL-03: a thread post waits in this Mac's outbox as its author's own pending post, beside
//! Central's answer, and only the author sees it; after the flush Central's page holds it once
//! and the pending list drops it.
use collaboration_client::{
    central_tool_port::{ItemView, PendingPostState, RequestStatus, WorkspaceAnswer},
    switchboard_workspace_ports::link_tool_result::{
        LinkToolOutput, LinkToolResult, OwnPendingPosts,
    },
};
use runtime_primitives::SyncTime;
use serde_json::json;

use super::stack_fixture::{AUTHOR, FIRST_POST, JoinedBoardStack, NEIGHBOUR, done, request};

const CASE: u8 = 0x22;
const POST_TEXT: &str = "Draft ready for review";

fn page_bodies(output: &LinkToolOutput) -> Vec<String> {
    let WorkspaceAnswer::Page { items, .. } = done(output) else {
        panic!("Central did not answer with a page: {output:?}");
    };
    items
        .iter()
        .map(|item| match item {
            ItemView::Post(post) => post.body.as_str().to_owned(),
            other => panic!("a post page held {other:?}"),
        })
        .collect()
}

fn pending_states(output: &LinkToolOutput) -> Vec<PendingPostState> {
    let Some(OwnPendingPosts::Listed { posts }) = &output.own_pending_posts else {
        panic!("the read listed no own pending posts: {output:?}");
    };
    posts.iter().map(|post| post.state.clone()).collect()
}

fn status(output: &LinkToolOutput) -> &RequestStatus {
    let LinkToolResult::Status { status, .. } = &output.result else {
        panic!("request_status answered no status: {output:?}");
    };
    status
}

#[tokio::test]
async fn a_post_is_only_its_author_s_pending_post_until_central_holds_it_once() {
    // Arrange
    let mut stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();
    let post_request = request(CASE, 9);
    let first_page = json!({"order":"oldestFirst","position":null});
    let posts_of = |caller: &str| {
        serde_json::from_value(json!({"callerSessionId":caller,"workspaceId":workspace,
            "scope":{"kind":"thread","threadId":thread},"cursor":first_page,"limit":20}))
        .unwrap()
    };
    let shown_to = |caller: &str| {
        serde_json::from_value(
            json!({"callerSessionId":caller,"workspaceId":workspace,"threadId":thread}),
        )
        .unwrap()
    };
    let status_for = |caller: &str| {
        serde_json::from_value(json!({"callerSessionId":caller,"workspaceId":workspace,
            "requestId":post_request}))
        .unwrap()
    };

    // Act: the author posts; it waits in the outbox.
    let posted = stack
        .client
        .thread_post(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "threadId":thread,"body":POST_TEXT,"addressees":[],"requestId":post_request}))
            .unwrap(),
        )
        .await
        .unwrap();
    let author_status = stack
        .client
        .request_status(status_for(AUTHOR))
        .await
        .unwrap();
    let neighbour_status = stack
        .client
        .request_status(status_for(NEIGHBOUR))
        .await
        .unwrap();
    let author_posts = stack.client.post_list(posts_of(AUTHOR)).await.unwrap();
    let author_thread = stack.client.thread_show(shown_to(AUTHOR)).await.unwrap();
    let neighbour_posts = stack.client.post_list(posts_of(NEIGHBOUR)).await.unwrap();
    let neighbour_thread = stack.client.thread_show(shown_to(NEIGHBOUR)).await.unwrap();

    // Assert: the author's own pending post, unseen by the neighbour, not yet in Central.
    let LinkToolResult::InOutbox { flush_at, .. } = posted.result else {
        panic!("the post was not kept in the outbox: {posted:?}");
    };
    assert_eq!(flush_at.to_rfc3339(), "2030-03-17T17:47:00+00:00");
    assert_eq!(
        posted.text.lines().next(),
        Some(format!("In outbox as request {post_request}; it leaves this Mac at 2030-03-17T17:47:00+00:00. Check it with request_status.").as_str())
    );
    assert_eq!(
        status(&author_status),
        &RequestStatus::InOutbox { flush_at }
    );
    // Catches a status read that is not scoped to the caller: the neighbour would see InOutbox.
    assert_eq!(status(&neighbour_status), &RequestStatus::NotFound);
    let in_outbox = PendingPostState::InOutbox {
        body: POST_TEXT.to_owned().try_into().unwrap(),
    };
    assert_eq!(pending_states(&author_posts), vec![in_outbox.clone()]);
    assert_eq!(pending_states(&author_thread), vec![in_outbox]);
    // Catches pending posts listed by machine rather than by caller: the neighbour would list
    // the author's post.
    assert_eq!(pending_states(&neighbour_posts), vec![]);
    assert_eq!(pending_states(&neighbour_thread), vec![]);
    assert_eq!(page_bodies(&author_posts), vec![FIRST_POST.to_owned()]);

    // Act: the minute mark passes and custody flushes the outbox.
    let report = stack
        .flush_at(SyncTime::from_unix_millis(flush_at.timestamp_millis()))
        .await;
    let settled_status = stack
        .client
        .request_status(status_for(AUTHOR))
        .await
        .unwrap();
    let settled_posts = stack.client.post_list(posts_of(AUTHOR)).await.unwrap();

    // Assert: Central's answer, the post once in Central's page, and no longer pending.
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(report.answered.len(), 1, "{report:?}");
    assert!(
        matches!(status(&settled_status), RequestStatus::Answered { .. }),
        "{settled_status:?}"
    );
    // Catches a duplicate: the post listed both in Central's page and as still pending.
    assert_eq!(
        page_bodies(&settled_posts),
        vec![FIRST_POST.to_owned(), POST_TEXT.to_owned()]
    );
    assert_eq!(pending_states(&settled_posts), vec![], "{settled_posts:?}");
    assert!(
        !settled_posts
            .text
            .contains(&format!("{POST_TEXT}\n{POST_TEXT}"))
    );
    stack.close().await;
}
