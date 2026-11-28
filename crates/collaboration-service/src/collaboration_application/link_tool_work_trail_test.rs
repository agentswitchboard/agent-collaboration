//! `work_trail_show`: one immediate List of a project's work log with the caller's tags.
use collaboration_protocol::central_tool_port::{
    CentralToolPayload, ListQuery, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_protocol::workspace_list_tools::{
    ListCursor, ListOrder, PageLimit, ProjectId, TrailTag, WorkTrailShowArguments,
};
use collaboration_protocol::workspace_tools::WorkspaceId;
use hegel::generators as gs;
use serde_json::json;

use super::test_fixture::{
    CALLER, admitted_caller, draw_answer, draw_id, expected_result, link_tools, read_answers, run,
};

const ACTOR: &str = "019a0000-0000-7000-8000-000000000076";
const ENTRY: &str = "019a0000-0000-7000-8000-000000000077";

#[hegel::test(test_cases = 100)]
fn work_trail_show_submits_one_list_of_the_project_s_work_log_with_the_generated_tags(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8006");
    let tags = case.draw(
        gs::vecs(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz-")
                .min_size(1)
                .max_size(16),
        )
        .max_size(3),
    );
    let order = if case.draw(gs::booleans()) {
        ListOrder::NewestFirst
    } else {
        ListOrder::OldestFirst
    };
    let limit = PageLimit::try_from(case.draw(gs::integers::<u16>().min_value(1))).unwrap();
    let trail_tags = |tags: &[String]| {
        tags.iter()
            .map(|tag| TrailTag::try_from(tag.clone()).unwrap())
            .collect::<Vec<_>>()
    };
    let done = json!({"kind":"done","answer":{"kind":"page","nextCursor":null,"items":[
        {"kind":"workLogEntry","item":{"entryId":ENTRY,"projectId":project,"author":ACTOR,
            "body":{"kind":"visible","body":"Chose the shared port"},"tags":["decision"]}}]}});
    let answers = read_answers(done, &workspace, json!({"kind":"project","id":project}));
    let (answer, success, port) = draw_answer(&case, answers);
    let input = WorkTrailShowArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        project_id: project.clone(),
        tags: trail_tags(&tags),
        cursor: ListCursor::start(order),
        limit,
    };

    // Act
    let output = run(link_tools(port.clone()).show_work_trail(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: None,
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::List {
                    query: ListQuery::WorkLog {
                        project_id: project.clone(),
                        tags: trail_tags(&tags),
                    },
                    cursor: ListCursor::start(order),
                    limit,
                },
            })
        )],
        "exactly one List of the work log, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            format!(
                "Items on this page: 1\n\nWork log entry ID: {ENTRY}\nProject ID: {project}\nAuthor: {ACTOR}\nTags: decision\nText: Chose the shared port\n\nNo more items"
            )
        );
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}
