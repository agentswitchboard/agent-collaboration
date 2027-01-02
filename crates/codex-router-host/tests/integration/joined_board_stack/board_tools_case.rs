//! DEL-02: every board read and immediate write, through the CLI's client on `/mcp/workspace`,
//! answered by real Central, plus one raw MCP `tools/call` over HTTP.
use collaboration_client::{
    central_tool_port::{ItemRef, ItemView, WorkspaceAnswer},
    switchboard_workspace_ports::link_tool_result::LinkToolOutput,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::stack_fixture::{AUTHOR, FIRST_POST, JoinedBoardStack, NEIGHBOUR, done, request};

const CASE: u8 = 0x21;

fn arguments<TArguments: DeserializeOwned>(value: Value) -> TArguments {
    serde_json::from_value(value).unwrap()
}

fn page_len(output: &LinkToolOutput) -> usize {
    let WorkspaceAnswer::Page { items, .. } = done(output) else {
        panic!("Central did not answer with a page: {output:?}");
    };
    items.len()
}

/// The first line of a tool's text, which names what Central answered.
fn first_line(output: &LinkToolOutput) -> &str {
    output.text.lines().next().unwrap_or_default()
}

#[tokio::test]
async fn every_board_tool_is_answered_by_real_central_through_the_workspace_endpoint() {
    // Arrange
    let stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();
    let project = stack.project.to_string();
    let client = &stack.client;
    let first_page = json!({"order":"oldestFirst","position":null});

    // Act: reads.
    let workspaces = client
        .workspace_list(arguments(json!({"callerSessionId":AUTHOR,
            "includeArchived":false,"cursor":first_page,"limit":20})))
        .await
        .unwrap();
    let areas = client
        .area_list(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "includeArchived":false,"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    let WorkspaceAnswer::Page { items, .. } = done(&areas) else {
        panic!("{areas:?}")
    };
    let [ItemView::Area(seed)] = items.as_slice() else {
        panic!("{items:?}")
    };
    let projects = client
        .project_list(arguments(json!({
            "callerSessionId":AUTHOR,"workspaceId":workspace,"areaId":seed.area_id,
            "cursor":first_page,"limit":20
        })))
        .await
        .unwrap();
    assert_eq!(page_len(&projects), 1);
    assert!(projects.text.contains("Project: Release 0.2"));
    assert!(projects.text.contains(&format!("Project ID: {project}")));
    let project_shown = client
        .project_show(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project}),
        ))
        .await
        .unwrap();
    let threads = client
        .thread_list(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "followedOnly":false,"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    let posts = client
        .post_list(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "scope":{"kind":"thread","threadId":thread},"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    let WorkspaceAnswer::Page { items, .. } = done(&posts) else {
        panic!("post_list did not answer with a page: {posts:?}");
    };
    let first_post = match items.first() {
        Some(collaboration_client::central_tool_port::ItemView::Post(post)) => {
            post.post_id.to_string()
        }
        other => panic!("the thread's first item is not its opening post: {other:?}"),
    };
    let post_shown = client
        .post_show(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "postId":first_post}),
        ))
        .await
        .unwrap();
    let found = client
        .post_search(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "scope":{"kind":"thread","threadId":thread},"text":"release",
            "cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    let raw = stack
        .raw_workspace_call(
            "workspace_list",
            json!({"callerSessionId":AUTHOR,"includeArchived":false,
                "cursor":first_page,"limit":20}),
        )
        .await;

    // Assert: reads.
    assert_eq!(page_len(&workspaces), 1, "{}", workspaces.text);
    assert!(
        workspaces.text.contains("Workspace: Release board"),
        "{}",
        workspaces.text
    );
    assert!(areas.text.contains("Area: Releases"), "{}", areas.text);
    assert_eq!(first_line(&project_shown), "Project: Release 0.2");
    assert!(
        threads.text.contains(&format!("Thread ID: {thread}")),
        "{}",
        threads.text
    );
    assert_eq!(page_len(&areas), 1, "{}", areas.text);
    assert!(
        matches!(done(&project_shown), WorkspaceAnswer::Item { .. }),
        "{}",
        project_shown.text
    );
    assert_eq!(page_len(&threads), 1, "{}", threads.text);
    assert_eq!(page_len(&posts), 1, "{}", posts.text);
    assert!(
        posts.text.contains(&format!("Text: {FIRST_POST}")),
        "{}",
        posts.text
    );
    assert!(post_shown.text.contains(FIRST_POST), "{}", post_shown.text);
    assert_eq!(page_len(&found), 1, "{}", found.text);
    assert_eq!(
        raw["result"]["structuredContent"]["result"],
        serde_json::to_value(&workspaces.result).unwrap(),
        "the raw MCP call answers what the client read"
    );
    assert_eq!(raw["result"]["isError"], false, "{raw}");

    // Act: immediate writes and the reads they feed.
    let added = client
        .work_trail_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"body":"Cut the release branch","category":"log","tags":[]}),
        ))
        .await
        .unwrap();
    let trail = client
        .work_trail_show(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"tags":[],"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    let joined = client
        .thread_join(arguments(
            json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
            "threadId":thread,"role":"participant","requestId":request(CASE, 5)}),
        ))
        .await
        .unwrap();
    let inbox = client
        .inbox_fetch(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "limit":20}),
        ))
        .await
        .unwrap();
    let through = match done(&inbox) {
        WorkspaceAnswer::Inbox { entries, .. } => entries
            .iter()
            .map(|entry| entry.position)
            .max()
            .unwrap_or_else(|| panic!("the author's inbox holds no change: {inbox:?}")),
        other => panic!("inbox_fetch did not answer an inbox: {other:?}"),
    };
    let acknowledged = client
        .inbox_acknowledge(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "scope":{"kind":"inbox"},"through":through,"requestId":request(CASE, 6)}),
        ))
        .await
        .unwrap();
    let left = client
        .thread_leave(arguments(
            json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
            "threadId":thread,"requestId":request(CASE, 8)}),
        ))
        .await
        .unwrap();
    let resolved = client
        .thread_resolve(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "threadId":thread,"reason":"Released","requestId":request(CASE, 7)}),
        ))
        .await
        .unwrap();

    // Assert: writes are Central's applied answers, and the trail shows the entry.
    assert!(
        matches!(
            done(&added),
            WorkspaceAnswer::Created {
                item: ItemRef::WorkLogEntry(_),
                ..
            }
        ),
        "{}",
        added.text
    );
    assert_eq!(page_len(&trail), 1, "{}", trail.text);
    assert!(
        trail.text.contains("Cut the release branch"),
        "{}",
        trail.text
    );
    let updated_thread = format!("Updated: thread {thread}");
    for (tool, output, line) in [
        ("thread_join", &joined, updated_thread.as_str()),
        ("thread_leave", &left, updated_thread.as_str()),
        ("thread_resolve", &resolved, updated_thread.as_str()),
        (
            "inbox_acknowledge",
            &acknowledged,
            "Marked read: your inbox through change 6",
        ),
    ] {
        assert!(output.result.succeeded(), "{tool}: {output:?}");
        assert_eq!(first_line(output), line, "{tool}");
    }
    assert!(
        first_line(&added).starts_with("Created: workLogEntry "),
        "{}",
        added.text
    );
    assert!(
        first_line(&inbox).starts_with("Unread changes on this page: "),
        "{}",
        inbox.text
    );

    let created_area = client
        .area_create(arguments(json!({
            "callerSessionId":AUTHOR,
            "workspaceId":workspace,
            "name":"Platform",
            "description":"Platform engineering area",
            "requestId":request(CASE, 9)
        })))
        .await
        .unwrap();
    let created_area_id = match done(&created_area) {
        WorkspaceAnswer::Created {
            item: ItemRef::Area(id),
            ..
        } => id.to_string(),
        other => panic!("area_create did not create an area: {other:?}"),
    };
    assert!(
        first_line(&created_area).starts_with("Created: area "),
        "{}",
        created_area.text
    );
    let project_page = |cursor: Value| {
        client.project_list(arguments(json!({
            "callerSessionId":AUTHOR,"workspaceId":workspace,"areaId":created_area_id,
            "cursor":cursor,"limit":1
        })))
    };
    let empty = project_page(first_page.clone()).await.unwrap();
    assert_eq!(page_len(&empty), 0);
    assert_eq!(first_line(&empty), "Items on this page: 0");

    let created_project = client
        .project_create(arguments(json!({
            "callerSessionId":AUTHOR,
            "workspaceId":workspace,
            "areaId":created_area_id,
            "title":"CLI Ergonomics",
            "description":"Ship workspace, area, and project create",
            "requestId":request(CASE, 10)
        })))
        .await
        .unwrap();
    let created_project_id = match done(&created_project) {
        WorkspaceAnswer::Created {
            item: ItemRef::Project(id),
            ..
        } => id.to_string(),
        other => panic!("project_create did not create a project: {other:?}"),
    };
    assert!(
        first_line(&created_project).starts_with("Created: project "),
        "{}",
        created_project.text
    );
    let created_project_shown = client
        .project_show(arguments(json!({
            "callerSessionId":AUTHOR,
            "workspaceId":workspace,
            "projectId":created_project_id
        })))
        .await
        .unwrap();
    assert_eq!(
        first_line(&created_project_shown),
        "Project: CLI Ergonomics"
    );

    let second = client
        .project_create(arguments(json!({
            "callerSessionId":AUTHOR,"workspaceId":workspace,"areaId":created_area_id,
            "title":"Second project","description":"Follow-up","requestId":request(CASE, 11)
        })))
        .await
        .unwrap();
    let WorkspaceAnswer::Created {
        item: ItemRef::Project(second_id),
        ..
    } = done(&second)
    else {
        panic!("{second:?}")
    };
    let first = project_page(first_page).await.unwrap();
    let WorkspaceAnswer::Page {
        items,
        next_cursor: Some(next),
    } = done(&first)
    else {
        panic!("{first:?}")
    };
    assert!(
        matches!(items.as_slice(), [ItemView::Project(row)] if row.project_id.as_str() == created_project_id)
    );
    let last = project_page(json!(next)).await.unwrap();
    let WorkspaceAnswer::Page {
        items,
        next_cursor: None,
    } = done(&last)
    else {
        panic!("{last:?}")
    };
    assert!(matches!(items.as_slice(), [ItemView::Project(row)] if &row.project_id == second_id));

    stack.close().await;
}
