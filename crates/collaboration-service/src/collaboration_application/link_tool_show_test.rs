//! `project_show` and `post_show`: each is one immediate Show of its item.
use central_tool_port::{CentralToolPayload, ItemRef, WorkspaceOperation, WorkspaceRequest};
use serde_json::json;
use switchboard_workspace_ports::workspace_tools::{
    PostId, PostShowArguments, ProjectId, ProjectShowArguments, WorkspaceId,
};

use super::test_fixture::{
    CALLER, admitted_caller, draw_answer, draw_id, expected_result, link_tools, non_success_text,
    read_answers, run,
};

const AREA: &str = "019a0000-0000-7000-8000-000000000071";
const ACTOR: &str = "019a0000-0000-7000-8000-000000000072";

#[hegel::test(test_cases = 100)]
fn project_show_submits_one_show_of_the_generated_project_and_returns_central_s_answer(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8002");
    let shown = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"project","item":{
        "projectId":project,"areaId":AREA,"title":"Router release","description":"Ship 0.2",
        "status":"onHold","lead":ACTOR}}}});
    let answers = read_answers(shown, &workspace, json!({"kind":"project","id":project}));
    let (answer, success, port) = draw_answer(&case, answers);
    let input = ProjectShowArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        project_id: project.clone(),
    };

    // Act
    let output = run(link_tools(port.clone()).show_project(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: None,
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::Show {
                    item: ItemRef::Project(project.clone()),
                },
            })
        )],
        "exactly one Show of the project, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            format!(
                "Project: Router release\nStatus: on hold\nProject ID: {project}\nArea ID: {AREA}\nLead: Unknown actor\nDescription: Ship 0.2"
            )
        );
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn post_show_submits_one_show_of_the_generated_post_and_returns_central_s_answer(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let post: PostId = draw_id(&case, "019f0000-0000-7000-8003");
    let shown = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"post","item":{
        "postId":post,"threadId":AREA,"author":ACTOR,"body":"Ready for review",
        "addressees":[{"kind":"projectRole","projectId":AREA,"role":"lead"}]}}}});
    let answers = read_answers(shown, &workspace, json!({"kind":"post","id":post}));
    let (answer, success, port) = draw_answer(&case, answers);
    let input = PostShowArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        post_id: post.clone(),
    };

    // Act
    let output = run(link_tools(port.clone()).show_post(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: None,
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::Show {
                    item: ItemRef::Post(post.clone()),
                },
            })
        )],
        "exactly one Show of the post, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            format!(
                "Post ID: {post}\nThread ID: {AREA}\nAuthor: Unknown actor\nAddressed to: lead of project {AREA}\nText: Ready for review"
            )
        );
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}
