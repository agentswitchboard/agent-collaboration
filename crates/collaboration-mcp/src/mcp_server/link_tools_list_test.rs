//! `thread_list`, `post_list` and `post_search` over MCP.
use collaboration_protocol::central_tool_port::{
    CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_protocol::workspace_list_tools::{
    ListCursor, ListOrder, PageLimit, PostScope, SearchQuery,
};
use serde_json::{Value, json};

use super::test_fixture::{
    READER, WORKSPACE, assert_refused_before_central, assert_success_only_for_done,
    assert_success_only_for_done_with_own_posts, with, without,
};

const AREA: &str = "019a0000-0000-7000-8000-000000000069";
const ITEM: &str = "019a0000-0000-7000-8000-00000000006a";

fn list(query: ListQuery) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: None,
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        operation: WorkspaceOperation::List {
            query,
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: PageLimit::try_from(20).unwrap(),
        },
    })
}

/// A last page holding one post.
fn post_page() -> (Value, String) {
    (
        json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[{"kind":"post",
            "item":{"postId":ITEM,"threadId":AREA,"author":AREA,"body":"Hi","addressees":[]}}]}}),
        format!(
            "Items on this page: 1\n\nPost ID: {ITEM}\nThread ID: {AREA}\nAuthor: {AREA}\nText: Hi\n\nNo more items"
        ),
    )
}

/// The refusals every list shares.
fn list_refusals(args: &Value) -> Vec<(Value, Value)> {
    vec![
        (
            with(args, "protocolVersion", json!(1)),
            json!({"kind":"removedInput","field":"protocolVersion"}),
        ),
        (
            with(args, "rangeTop", json!(40)),
            json!({"kind":"removedInput","field":"rangeTop"}),
        ),
        (without(args, "cursor"), json!({"kind":"invalidArguments"})),
        (without(args, "limit"), json!({"kind":"invalidArguments"})),
        (
            with(args, "limit", json!(0)),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "cursor", json!({"order":"sideways"})),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(args, "callerSessionId", json!("someone-else")),
            json!({"kind":"caller","reason":"unknownSession"}),
        ),
    ]
}

/// A post read's refusals: the shared ones, plus the project scope refused by name.
fn post_refusals(args: &Value) -> Vec<(Value, Value)> {
    let mut cases = list_refusals(args);
    cases.push((
        with(args, "scope", json!({"kind":"project","projectId":ITEM})),
        json!({"kind":"removedInput","field":"projectPostScope"}),
    ));
    cases.push((
        with(args, "scope", json!({"kind":"area"})),
        json!({"kind":"invalidArguments"}),
    ));
    cases
}

fn thread_list_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"areaId":AREA,"followedOnly":true,
        "cursor":{"order":"oldestFirst"},"limit":20})
}

fn post_list_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,
        "scope":{"kind":"thread","threadId":AREA},"cursor":{"order":"oldestFirst"},"limit":20})
}

fn post_search_args() -> Value {
    json!({"callerSessionId":READER,"workspaceId":WORKSPACE,"scope":{"kind":"workspace"},
        "text":"release","cursor":{"order":"oldestFirst"},"limit":20})
}

#[tokio::test]
async fn thread_list_is_a_success_only_for_central_s_done_answer() {
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}});
    assert_success_only_for_done(
        "thread_list",
        thread_list_args(),
        &done,
        "Items on this page: 0\n\nNo more items",
        list(ListQuery::Threads {
            area_id: Some(AREA.parse().unwrap()),
            followed_only: true,
        }),
    )
    .await;
}

#[tokio::test]
async fn thread_list_without_an_area_or_followed_only_lists_the_whole_workspace() {
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[]}});
    let args = without(&without(&thread_list_args(), "areaId"), "followedOnly");
    assert_success_only_for_done(
        "thread_list",
        args,
        &done,
        "Items on this page: 0\n\nNo more items",
        list(ListQuery::Threads {
            area_id: None,
            followed_only: false,
        }),
    )
    .await;
}

#[tokio::test]
async fn thread_list_refuses_removed_invalid_and_unadmitted_input_before_central() {
    assert_refused_before_central("thread_list", list_refusals(&thread_list_args())).await;
}

#[tokio::test]
async fn post_list_is_a_success_only_for_central_s_done_answer() {
    let (done, text) = post_page();
    assert_success_only_for_done_with_own_posts(
        "post_list",
        post_list_args(),
        &done,
        &text,
        list(ListQuery::Posts {
            scope: PostScope::Thread {
                thread_id: AREA.parse().unwrap(),
            },
        }),
        Some(json!({"state":"listed","posts":[]})),
    )
    .await;
}

#[tokio::test]
async fn post_list_refuses_the_project_scope_by_name_and_other_bad_input_before_central() {
    assert_refused_before_central("post_list", post_refusals(&post_list_args())).await;
}

#[tokio::test]
async fn post_search_is_a_success_only_for_central_s_done_answer() {
    let (done, text) = post_page();
    assert_success_only_for_done(
        "post_search",
        post_search_args(),
        &done,
        &text,
        list(ListQuery::SearchPosts {
            scope: PostScope::Workspace,
            text: SearchQuery::try_from("release".to_owned()).unwrap(),
        }),
    )
    .await;
}

#[tokio::test]
async fn post_search_refuses_the_project_scope_by_name_and_other_bad_input_before_central() {
    let mut cases = post_refusals(&post_search_args());
    cases.push((
        without(&post_search_args(), "text"),
        json!({"kind":"invalidArguments"}),
    ));
    assert_refused_before_central("post_search", cases).await;
}
