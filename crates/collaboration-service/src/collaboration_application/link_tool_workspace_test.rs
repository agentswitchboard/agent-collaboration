//! `workspace_list`: one immediate List of the workspace directory, naming no workspace.
use central_tool_port::{CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest};
use hegel::generators as gs;
use serde_json::json;
use switchboard_workspace_ports::workspace_list_tools::{
    ListCursor, ListOrder, PageLimit, WorkspaceListArguments,
};
use switchboard_workspace_ports::workspace_tools::WorkspaceId;

use super::test_fixture::{
    CALLER, admitted_caller, draw_answer, draw_id, expected_result, link_tools, non_success_text,
    read_answers, run,
};

#[hegel::test(test_cases = 100)]
fn workspace_list_submits_one_directory_list_that_names_no_workspace(case: hegel::TestCase) {
    // Arrange
    let listed: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8009");
    let include_archived = case.draw(gs::booleans());
    let order = if case.draw(gs::booleans()) {
        ListOrder::NewestFirst
    } else {
        ListOrder::OldestFirst
    };
    let limit = PageLimit::try_from(case.draw(gs::integers::<u16>().min_value(1))).unwrap();
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[
        {"kind":"workspace","item":{"workspaceId":listed,"name":"Operations",
            "description":"Shared runbooks","state":"archived"}}]}});
    let answers = read_answers(done, &listed, json!({"kind":"workspace","id":listed}));
    let (answer, success, port) = draw_answer(&case, answers);
    let input = WorkspaceListArguments {
        caller_session_id: CALLER.parse().unwrap(),
        include_archived,
        cursor: ListCursor::start(order),
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).list_workspaces(input));

    // Assert
    let submitted = port.submitted();
    assert_eq!(
        submitted,
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: None,
                workspace_id: None,
                operation: WorkspaceOperation::List {
                    query: ListQuery::Workspaces { include_archived },
                    cursor: ListCursor::start(order),
                    limit,
                },
            })
        )],
        "exactly one directory List, with no workspace and no write ID"
    );
    assert!(
        submitted.iter().all(|(_, payload)| matches!(
            payload,
            CentralToolPayload::Workspace(WorkspaceRequest {
                workspace_id: None,
                ..
            })
        )),
        "the directory query carries no workspace ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            format!(
                "Items on this page: 1\n\nWorkspace: Operations\nState: archived\nWorkspace ID: {listed}\nDescription: Shared runbooks\n\nNo more items"
            )
        );
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}
