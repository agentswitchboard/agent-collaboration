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
            "body":"Chose the shared port","tags":["decision"],"category":"decisionAgent",
            "standing":{"state":"current"},"deliverableId":null}}]}});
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
                "Items on this page: 1\n\nWork log entry ID: {ENTRY}\nProject ID: {project}\nAuthor: {ACTOR}\nCategory: decision by an agent\nStanding: current\nTags: decision\nText: Chose the shared port\n\nNo more items"
            )
        );
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn work_trail_add_submits_one_entry_with_its_category_supersede_and_deliverable_under_one_id(
    case: hegel::TestCase,
) {
    use collaboration_protocol::central_tool_port::{CentralSubmission, RequestId};
    use collaboration_protocol::work_trail_write_tools::{
        DeliverableId, TrailText, WorkLogCategory, WorkLogEntryId, WorkTrailAddArguments,
    };

    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8006");
    let category = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => WorkLogCategory::DecisionAgent,
        1 => WorkLogCategory::DecisionOwner,
        _ => WorkLogCategory::Log,
    };
    let supersedes: Option<WorkLogEntryId> = case
        .draw(gs::booleans())
        .then(|| draw_id(&case, "019f0000-0000-7000-8030"));
    let deliverable_id: Option<DeliverableId> = case
        .draw(gs::booleans())
        .then(|| draw_id(&case, "019f0000-0000-7000-8031"));
    let request_id: RequestId = draw_id(&case, "019f0000-0000-7000-8032");
    let refused = json!({"kind":"refused","answer":{"kind":"ownerDecisionNeedsPerson"}});
    let created = json!({"kind":"done","answer":{"kind":"created",
        "item":{"kind":"workLogEntry","id":ENTRY},"position":9}});
    let (result, success) = if case.draw(gs::booleans()) {
        (created, true)
    } else {
        (refused, false)
    };
    let port = std::sync::Arc::new(crate::FakeCentralToolPort::answering([Ok(
        CentralSubmission::Answered(super::test_fixture::workspace_reply(result)),
    )]));
    let input = WorkTrailAddArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        project_id: project.clone(),
        body: TrailText::try_from("Chose the outbox".to_owned()).unwrap(),
        category,
        tags: vec![TrailTag::try_from("decision".to_owned()).unwrap()],
        supersedes: supersedes.clone(),
        deliverable_id: deliverable_id.clone(),
        request_id: Some(request_id.clone()),
    };

    // Act
    let output = run(link_tools(port.clone()).add_work_trail_entry(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: Some(request_id),
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::WorkLogAdd {
                    project_id: project,
                    body: TrailText::try_from("Chose the outbox".to_owned()).unwrap(),
                    tags: vec![TrailTag::try_from("decision".to_owned()).unwrap()],
                    category,
                    supersedes,
                    deliverable_id,
                },
            })
        )],
        "exactly one immediate WorkLogAdd under the caller's request ID"
    );
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            format!("Created: workLogEntry {ENTRY}\nChange: 9")
        );
    } else {
        assert!(
            output
                .text
                .starts_with("Refused by Central: an owner decision needs a signed-in person"),
            "{}",
            output.text
        );
    }
}
