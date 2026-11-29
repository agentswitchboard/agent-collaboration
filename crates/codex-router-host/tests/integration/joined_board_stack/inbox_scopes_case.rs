//! The inbox on both scopes over the joined stack: the workspace inbox and one thread's pages
//! continue where the last page ended; a thread acknowledgement hides only that thread's
//! changes from both scopes and a workspace acknowledgement hides what it covers; a link removed
//! from a followed post stays in both scopes as removed.
use collaboration_client::{
    central_tool_port::{ChangeEvent, ItemRef, ItemView, WorkspaceAnswer, WorkspaceOperation},
    switchboard_workspace_ports::{
        link_tool_result::LinkToolOutput, thread_write_tools::ThreadCreateArguments,
    },
};
use serde_json::{Value, json};
use workspace_ids::ThreadId;
use workspace_model::ReferenceSource;

use super::stack_fixture::{AUTHOR, JoinedBoardStack, done, request, session};

const CASE: u8 = 0x26;

/// One inbox page: each entry's position and change, where the next page starts, and the
/// read mark it reports.
#[derive(Debug, PartialEq)]
struct InboxPage {
    entries: Vec<(u64, ChangeEvent)>,
    next_after: Option<u64>,
    read_through: u64,
}

fn page_of(output: &LinkToolOutput) -> InboxPage {
    let WorkspaceAnswer::Inbox {
        entries,
        next_after_position,
        read_through,
    } = done(output)
    else {
        panic!("inbox_fetch did not answer an inbox: {output:?}");
    };
    InboxPage {
        entries: entries
            .iter()
            .map(|entry| (entry.position.get(), entry.change.event.clone()))
            .collect(),
        next_after: next_after_position.map(|position| position.get()),
        read_through: read_through.get(),
    }
}

fn positions(page: &InboxPage) -> Vec<u64> {
    page.entries.iter().map(|(position, _)| *position).collect()
}

async fn fetch(
    stack: &JoinedBoardStack,
    thread: Option<&ThreadId>,
    after: Option<u64>,
    limit: u16,
) -> InboxPage {
    let arguments = json!({"callerSessionId":AUTHOR,"workspaceId":stack.workspace.to_string(),
        "limit":limit,"threadId":thread.map(ToString::to_string),"after":after});
    let output = stack
        .client
        .inbox_fetch(serde_json::from_value(arguments).unwrap())
        .await
        .unwrap();
    page_of(&output)
}

async fn acknowledge(stack: &JoinedBoardStack, scope: Value, through: u64, index: u8) {
    let output = stack
        .client
        .inbox_acknowledge(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,
                "workspaceId":stack.workspace.to_string(),"scope":scope,"through":through,
                "requestId":request(CASE, index)}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        matches!(done(&output), WorkspaceAnswer::Marked { .. }),
        "{output:?}"
    );
}

#[tokio::test]
async fn both_inbox_scopes_page_acknowledge_and_keep_a_removed_link() {
    // Arrange: thread A (the stack's) and its first post; thread B and its first post; then a
    // link added to A's first post and removed.
    let stack = JoinedBoardStack::start(CASE).await;
    let first = stack.thread.clone();
    let area = stack
        .client
        .area_list(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,
                "workspaceId":stack.workspace.to_string(),
                "cursor":{"order":"oldestFirst","position":null},"limit":20}))
            .unwrap(),
        )
        .await
        .unwrap();
    let WorkspaceAnswer::Page { items, .. } = done(&area) else {
        panic!("area_list answered no page: {area:?}");
    };
    let Some(ItemView::Area(area)) = items.first() else {
        panic!("the board has no area: {items:?}");
    };
    let created = stack
        .client
        .thread_create(ThreadCreateArguments {
            caller_session_id: session(AUTHOR),
            workspace_id: stack.workspace.clone(),
            area_id: area.area_id.clone(),
            title: "Release 0.3".to_owned().try_into().unwrap(),
            body: "Planning the next release".to_owned().try_into().unwrap(),
            addressees: vec![],
            request_id: Some(request(CASE, 5)),
        })
        .await
        .unwrap();
    let WorkspaceAnswer::Created {
        item: ItemRef::Thread(second),
        ..
    } = done(&created)
    else {
        panic!("thread_create did not create a thread: {created:?}");
    };
    let second = second.clone();
    let first_posts = stack
        .client
        .post_list(
            serde_json::from_value(json!({"callerSessionId":AUTHOR,
                "workspaceId":stack.workspace.to_string(),
                "scope":{"kind":"thread","threadId":first.to_string()},
                "cursor":{"order":"oldestFirst","position":null},"limit":20}))
            .unwrap(),
        )
        .await
        .unwrap();
    let WorkspaceAnswer::Page { items, .. } = done(&first_posts) else {
        panic!("post_list answered no page: {first_posts:?}");
    };
    let Some(ItemView::Post(first_post)) = items.first() else {
        panic!("thread A has no post: {items:?}");
    };
    let WorkspaceAnswer::Created {
        item: ItemRef::Link(link),
        ..
    } = stack
        .apply_in_workspace(
            request(CASE, 6),
            WorkspaceOperation::AddLink {
                source: ReferenceSource::Post(first_post.post_id.clone()),
                url: "https://example.invalid/release-notes".to_owned(),
                title: "Release notes".to_owned(),
                details: None,
            },
        )
        .await
    else {
        panic!("Central did not add the link");
    };
    stack
        .apply_in_workspace(
            request(CASE, 7),
            WorkspaceOperation::RemoveLink { link_id: link },
        )
        .await;

    // Act: every unread change, then the workspace inbox two at a time and thread A alone.
    let everything = fetch(&stack, None, None, 20).await;
    let workspace_pages = {
        let mut pages = vec![fetch(&stack, None, None, 2).await];
        while let Some(after) = pages.last().unwrap().next_after {
            pages.push(fetch(&stack, None, Some(after), 2).await);
        }
        pages
    };
    let thread_a = fetch(&stack, Some(&first), None, 20).await;

    // Assert: six changes in order; the pages continue where each ended and together are the
    // whole inbox; thread A's page holds only its own, and the removed link is in both scopes.
    let all = positions(&everything);
    let events: Vec<ChangeEvent> = everything.entries.iter().map(|(_, e)| e.clone()).collect();
    assert_eq!(
        events,
        vec![
            ChangeEvent::Created,
            ChangeEvent::Posted,
            ChangeEvent::Created,
            ChangeEvent::Posted,
            ChangeEvent::Created,
            ChangeEvent::Removed,
        ],
        "thread A, its post, thread B, its post, the link added and removed: {everything:?}"
    );
    let [a, a_post, b, b_post, link_added, link_removed] = all[..] else {
        panic!("six changes: {all:?}");
    };
    assert_eq!(workspace_pages.len(), 3, "{workspace_pages:?}");
    assert_eq!(
        workspace_pages
            .iter()
            .flat_map(positions)
            .collect::<Vec<_>>(),
        all
    );
    assert_eq!(
        workspace_pages
            .iter()
            .map(|page| page.next_after)
            .collect::<Vec<_>>(),
        vec![Some(a_post), Some(b_post), None]
    );
    assert_eq!(
        positions(&thread_a),
        vec![a, a_post, link_added, link_removed]
    );
    assert!(
        thread_a
            .entries
            .contains(&(link_removed, ChangeEvent::Removed))
    );

    // Act: acknowledge thread A through its post.
    acknowledge(
        &stack,
        json!({"kind":"thread","thread_id":first.to_string()}),
        a_post,
        8,
    )
    .await;
    let workspace_after_thread_mark = fetch(&stack, None, None, 20).await;
    let thread_after_thread_mark = fetch(&stack, Some(&first), None, 20).await;
    let first_short_page = fetch(&stack, None, None, 2).await;

    // Assert: A's acknowledged changes are gone from both scopes; B's and A's later stay.
    assert_eq!(
        positions(&workspace_after_thread_mark),
        vec![b, b_post, link_added, link_removed]
    );
    // Catches a mark applied only after Central's page limit: the first two changes would be
    // A's acknowledged ones, dropped from a page then left short.
    assert_eq!(positions(&first_short_page), vec![b, b_post]);
    assert_eq!(first_short_page.next_after, Some(b_post));
    assert_eq!(workspace_after_thread_mark.read_through, 0);
    assert_eq!(
        positions(&thread_after_thread_mark),
        vec![link_added, link_removed]
    );
    assert_eq!(thread_after_thread_mark.read_through, a_post);

    // Act: acknowledge the workspace inbox through B's post.
    acknowledge(&stack, json!({"kind":"inbox"}), b_post, 9).await;
    let workspace_after_inbox_mark = fetch(&stack, None, None, 20).await;
    let thread_b_after_inbox_mark = fetch(&stack, Some(&second), None, 20).await;

    // Assert: only the link's changes, after both marks, remain; the removal is still there.
    assert_eq!(
        workspace_after_inbox_mark,
        InboxPage {
            entries: vec![
                (link_added, ChangeEvent::Created),
                (link_removed, ChangeEvent::Removed)
            ],
            next_after: None,
            read_through: b_post,
        }
    );
    assert_eq!(positions(&thread_b_after_inbox_mark), Vec::<u64>::new());
    stack.close().await;
}
