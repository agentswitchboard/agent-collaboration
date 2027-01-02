//! `thread_list`, `post_list` and `post_search`: each is one immediate List with the caller's
//! scope, cursor and limit passed to Central unchanged.
use central_tool_port::{CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::workspace_list_tools::{
    AreaId, AreaListArguments, ChangePosition, ListCursor, ListOrder, PageLimit, PostListArguments,
    PostScope, PostSearchArguments, ProjectListArguments, SearchQuery, ThreadListArguments,
};
use switchboard_workspace_ports::workspace_tools::WorkspaceId;

use super::test_fixture::{
    CALLER, admitted_caller, draw_answer, draw_domain_text, draw_id, expected_result, link_tools,
    non_success_text, read_answers, run,
};

const AREA: &str = "019a0000-0000-7000-8000-000000000073";
const ACTOR: &str = "019a0000-0000-7000-8000-000000000074";
const ITEM: &str = "019a0000-0000-7000-8000-000000000075";

/// A drawn cursor: either end, from the start or past a drawn position.
fn draw_cursor(case: &hegel::TestCase) -> ListCursor {
    let start = ListCursor::start(if case.draw(gs::booleans()) {
        ListOrder::NewestFirst
    } else {
        ListOrder::OldestFirst
    });
    if case.draw(gs::booleans()) {
        let position = case.draw(
            gs::integers::<u64>()
                .min_value(0)
                .max_value(9_007_199_254_740_991),
        );
        start.continue_past(ChangePosition::try_from(position).unwrap())
    } else {
        start
    }
}

fn draw_limit(case: &hegel::TestCase) -> PageLimit {
    PageLimit::try_from(case.draw(gs::integers::<u16>().min_value(1))).unwrap()
}

fn draw_scope(case: &hegel::TestCase) -> PostScope {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => PostScope::Workspace,
        1 => PostScope::Area {
            area_id: draw_id(case, "019f0000-0000-7000-8004"),
        },
        _ => PostScope::Thread {
            thread_id: draw_id(case, "019f0000-0000-7000-8005"),
        },
    }
}

/// Central's page holding `item`, with a next cursor past change 9.
fn page_of(item: Value) -> Value {
    json!({"kind":"done","answer":{"kind":"page","items":[item],
        "nextCursor":{"order":"newestFirst","position":9}}})
}

fn paged(item_text: &str) -> String {
    format!(
        "Items on this page: 1\n\n{item_text}\n\nNext page: pass cursor {{\"order\":\"newestFirst\",\"position\":9}}"
    )
}

fn list_request(
    workspace: WorkspaceId,
    query: ListQuery,
    cursor: ListCursor,
    limit: PageLimit,
) -> CentralToolPayload {
    CentralToolPayload::Workspace(WorkspaceRequest {
        request_id: None,
        workspace_id: Some(workspace),
        operation: WorkspaceOperation::List {
            query,
            cursor,
            limit,
        },
    })
}

fn post_item() -> Value {
    json!({"kind":"post","item":{"postId":ITEM,"threadId":AREA,"author":ACTOR,
        "body":"Ready","addressees":[]}})
}

const POST_TEXT: &str = "Post ID: 019a0000-0000-7000-8000-000000000075\nThread ID: 019a0000-0000-7000-8000-000000000073\nAuthor: 019a0000-0000-7000-8000-000000000074\nText: Ready";

#[hegel::test(test_cases = 100)]
fn thread_list_submits_one_list_of_threads_with_the_generated_scope_cursor_and_limit(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area: Option<AreaId> = case
        .draw(gs::booleans())
        .then(|| draw_id(&case, "019f0000-0000-7000-8004"));
    let followed_only = case.draw(gs::booleans());
    let cursor = draw_cursor(&case);
    let limit = draw_limit(&case);
    let thread = json!({"kind":"thread","item":{"thread":{"threadId":ITEM,"areaId":AREA,
        "title":"Release","creator":ACTOR,"state":"resolved"},"me":null,"observed_through":0}});
    let answers = read_answers(
        page_of(thread),
        &workspace,
        json!({"kind":"workspace","id":workspace}),
    );
    let (answer, success, port) = draw_answer(&case, answers);
    let input = ThreadListArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        area_id: area.clone(),
        followed_only,
        cursor,
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).list_threads(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            list_request(
                workspace,
                ListQuery::Threads {
                    area_id: area,
                    followed_only
                },
                cursor,
                limit
            )
        )],
        "exactly one List of threads, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            paged(&format!(
                "Thread: Release\nState: resolved\nThread ID: {ITEM}\nArea ID: {AREA}\nCreated by: {ACTOR}"
            ))
        );
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn post_list_submits_one_list_of_posts_in_the_generated_scope(case: hegel::TestCase) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let scope = draw_scope(&case);
    let cursor = draw_cursor(&case);
    let limit = draw_limit(&case);
    let answers = read_answers(
        page_of(post_item()),
        &workspace,
        json!({"kind":"workspace","id":workspace}),
    );
    let (answer, success, port) = draw_answer(&case, answers);
    let input = PostListArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        scope: scope.clone(),
        cursor,
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).list_posts(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            list_request(workspace, ListQuery::Posts { scope }, cursor, limit)
        )],
        "exactly one List of posts, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, paged(POST_TEXT));
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn post_search_submits_one_search_of_the_generated_text_in_the_generated_scope(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let scope = draw_scope(&case);
    let text: SearchQuery = draw_domain_text(&case, 64);
    let cursor = draw_cursor(&case);
    let limit = draw_limit(&case);
    let answers = read_answers(
        page_of(post_item()),
        &workspace,
        json!({"kind":"workspace","id":workspace}),
    );
    let (answer, success, port) = draw_answer(&case, answers);
    let input = PostSearchArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        scope: scope.clone(),
        text: text.clone(),
        cursor,
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).search_posts(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            list_request(
                workspace,
                ListQuery::SearchPosts { scope, text },
                cursor,
                limit
            )
        )],
        "exactly one search of posts, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, paged(POST_TEXT));
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn area_list_submits_one_list_of_the_workspace_s_areas_and_words_each_area(case: hegel::TestCase) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let include_archived = case.draw(gs::booleans());
    let cursor = draw_cursor(&case);
    let limit = draw_limit(&case);
    let area = json!({"kind":"area","item":{"areaId":AREA,"workspaceId":workspace,
        "name":"Releases","description":"Release coordination","state":"open"}});
    let answers = read_answers(
        page_of(area),
        &workspace,
        json!({"kind":"workspace","id":workspace}),
    );
    let (answer, success, port) = draw_answer(&case, answers);
    let input = AreaListArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        include_archived,
        cursor,
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).list_areas(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            list_request(
                workspace,
                ListQuery::Areas { include_archived },
                cursor,
                limit
            )
        )],
        "exactly one List of areas, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            paged(&format!(
                "Area: Releases\nState: open\nArea ID: {AREA}\nDescription: Release coordination"
            ))
        );
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn project_list_submits_one_list_of_the_area_s_projects_and_words_each_project(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area_id: AreaId = draw_id(&case, "019f0000-0000-7000-8001");
    let cursor = draw_cursor(&case);
    let limit = draw_limit(&case);
    let project = json!({"kind":"project","item":{"projectId":ITEM,"areaId":area_id,
        "title":"Release 0.2","description":"Ship it","status":"open","lead":ACTOR}});
    let answers = read_answers(
        page_of(project),
        &workspace,
        json!({"kind":"workspace","id":workspace}),
    );
    let (answer, success, port) = draw_answer(&case, answers);
    let input = ProjectListArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        area_id: area_id.clone(),
        cursor,
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).list_projects(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            list_request(
                workspace,
                ListQuery::Projects {
                    area_id: area_id.clone()
                },
                cursor,
                limit
            )
        )],
        "exactly one List of projects, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            paged(&format!(
                "Project: Release 0.2\nStatus: open\nProject ID: {ITEM}\nArea ID: {area_id}\nLead: {ACTOR}\nDescription: Ship it"
            ))
        );
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}
