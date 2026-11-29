//! A post written while Central is unreachable waits in this Mac's outbox. Every read that
//! covers its thread lists it as its author's own pending post, and only the author's; once
//! Central is back and the outbox flushes, Central's page and thread hold it once and no read
//! lists it as pending.
use collaboration_client::{
    central_tool_port::{PendingPostState, RequestStatus},
    switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult},
};
use runtime_primitives::SyncTime;
use serde_json::{Value, json};

use super::stack_fixture::{
    AUTHOR, FIRST_POST, JoinedBoardStack, NEIGHBOUR, page_bodies, pending_states, request, status,
};

const CASE: u8 = 0x25;
const POST_TEXT: &str = "Written while Central was away";

/// The three reads that cover the post's thread, for one caller.
struct ThreadReads {
    workspace_posts: LinkToolOutput,
    thread_posts: LinkToolOutput,
    thread: LinkToolOutput,
}

async fn read_thread(stack: &JoinedBoardStack, caller: &str) -> ThreadReads {
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();
    let posts_in = |scope: Value| {
        serde_json::from_value(json!({"callerSessionId":caller,"workspaceId":workspace,
            "scope":scope,"cursor":{"order":"oldestFirst","position":null},"limit":20}))
        .unwrap()
    };
    ThreadReads {
        workspace_posts: stack
            .client
            .post_list(posts_in(json!({"kind":"workspace"})))
            .await
            .unwrap(),
        thread_posts: stack
            .client
            .post_list(posts_in(json!({"kind":"thread","threadId":thread})))
            .await
            .unwrap(),
        thread: stack
            .client
            .thread_show(
                serde_json::from_value(
                    json!({"callerSessionId":caller,"workspaceId":workspace,"threadId":thread}),
                )
                .unwrap(),
            )
            .await
            .unwrap(),
    }
}

impl ThreadReads {
    fn pending(&self) -> [Vec<PendingPostState>; 3] {
        [
            pending_states(&self.workspace_posts),
            pending_states(&self.thread_posts),
            pending_states(&self.thread),
        ]
    }

    fn answered_by_central(&self) -> [bool; 3] {
        [&self.workspace_posts, &self.thread_posts, &self.thread]
            .map(|output| matches!(output.result, LinkToolResult::Answered { .. }))
    }
}

#[tokio::test]
async fn a_post_written_while_central_is_away_is_pending_until_it_lands_once() {
    // Arrange: Central's link is down before the author writes.
    let mut stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();
    let post_request = request(CASE, 9);
    let status_of_post = || {
        serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "requestId":post_request}))
        .unwrap()
    };
    stack.interrupt_central().await;

    // Act: the author posts and both sessions read the thread while Central is away.
    let posted = stack
        .client
        .thread_post(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "threadId":thread,"body":POST_TEXT,"addressees":[],"requestId":post_request}))
            .unwrap(),
        )
        .await
        .unwrap();
    let author_offline = read_thread(&stack, AUTHOR).await;
    let neighbour_offline = read_thread(&stack, NEIGHBOUR).await;

    // Assert: kept in the outbox; listed as pending on every read of the author's, none of
    // the neighbour's, while no read is Central's answer.
    let LinkToolResult::InOutbox { flush_at, .. } = posted.result else {
        panic!("the post was not kept in the outbox: {posted:?}");
    };
    let in_outbox = PendingPostState::InOutbox {
        body: POST_TEXT.to_owned().try_into().unwrap(),
    };
    assert_eq!(author_offline.answered_by_central(), [false; 3]);
    assert_eq!(
        author_offline.pending(),
        [
            vec![in_outbox.clone()],
            vec![in_outbox.clone()],
            vec![in_outbox]
        ],
        "workspace post_list, thread post_list and thread_show"
    );
    // Catches pending posts listed by machine rather than by caller.
    assert_eq!(neighbour_offline.pending(), [vec![], vec![], vec![]]);

    // Act: Central comes back; the Mac redials and the outbox flushes.
    stack.resume_central().await;
    let report = stack
        .flush_until_answered(SyncTime::from_unix_millis(flush_at.timestamp_millis()))
        .await;
    let settled_status = stack.client.request_status(status_of_post()).await.unwrap();
    let author_settled = read_thread(&stack, AUTHOR).await;
    let neighbour_settled = read_thread(&stack, NEIGHBOUR).await;

    // Assert: Central holds the post once and no read lists it as pending.
    assert_eq!(report.answered.len(), 1, "{report:?}");
    assert!(
        matches!(status(&settled_status), RequestStatus::Answered { .. }),
        "{settled_status:?}"
    );
    assert_eq!(author_settled.answered_by_central(), [true; 3]);
    let both_posts = vec![FIRST_POST.to_owned(), POST_TEXT.to_owned()];
    // Catches a duplicate: the flushed post held twice, or once in Central and once pending.
    assert_eq!(page_bodies(&author_settled.workspace_posts), both_posts);
    assert_eq!(page_bodies(&author_settled.thread_posts), both_posts);
    assert_eq!(
        page_bodies(&neighbour_settled.thread_posts),
        both_posts,
        "the neighbour reads the post from Central once it lands"
    );
    // Catches a thread view that keeps listing a post it already reflects.
    assert_eq!(author_settled.pending(), [vec![], vec![], vec![]]);
    assert_eq!(neighbour_settled.pending(), [vec![], vec![], vec![]]);
    stack.close().await;
}
