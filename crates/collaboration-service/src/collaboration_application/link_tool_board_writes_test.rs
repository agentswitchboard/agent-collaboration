//! `area_update`, `area_archive`, `project_update`, `project_set_status`, `deliverable_create`,
//! `issue_create`, `issue_update` and `issue_set_status`: each is one workspace write carrying
//! the caller's own request ID unchanged, or a fresh UUIDv7 stamped from the injected clock, and
//! returns Central's answer unchanged.
use std::sync::Arc;

use central_tool_port::{
    CentralSubmission, CentralToolPayload, LinkRefusal, MessageFrontRefusal, RequestId,
    WorkspaceOperation, WorkspaceRequest,
};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult};
use switchboard_workspace_ports::work_item_write_tools::{
    DeliverableCreateArguments, DeliverableId, IssueCreateArguments, IssueId,
    IssueSetStatusArguments, IssueTitle, IssueUpdateArguments,
};
use switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};
use switchboard_workspace_ports::workspace_write_tools::{
    AreaArchiveArguments, AreaId, AreaUpdateArguments, Description, ProjectSetStatusArguments,
    ProjectUpdateArguments, RequiredDescription, ResourceName, WorkStatus,
};

use super::LinkToolOperations;
use super::test_fixture::{
    CALLER, MACHINE, draw_id, expected_result, link_tools_at, run, workspace_reply,
};
use super::tests::CountingSessions;
use super::write_tests::{
    assert_write_id, draw_clock, draw_requested, pick, submitted_write, write_answers,
};
use crate::FakeCentralToolPort;
use crate::collaboration_application::message_operations::V0MessageAdmission;

/// Central's done answer for one write and the text an agent reads for it.
struct DoneAnswer {
    answer: Value,
    text: String,
}

/// Central applied the write: `change` is `created` or `updated`, at change position 5.
fn changed(change: &str, kind: &str, id: &str) -> DoneAnswer {
    let heading = if change == "created" {
        "Created"
    } else {
        "Updated"
    };
    DoneAnswer {
        answer: json!({"kind":"done","answer":{"kind":change,
            "item":{"kind":kind,"id":id},"position":5}}),
        text: format!("{heading}: {kind} {id}\nChange: 5"),
    }
}

/// Central found the item already in the requested state.
fn unchanged(kind: &str, id: &str) -> DoneAnswer {
    DoneAnswer {
        answer: json!({"kind":"done","answer":{"kind":"unchanged","item":{"kind":kind,"id":id}}}),
        text: format!("Unchanged: {kind} {id} was already in that state"),
    }
}

/// One write's contract, for any drawn caller request ID, clock and port answer: exactly one
/// workspace request carrying `operation` under the right write ID, Central's answer returned
/// unchanged, a success only for its done answer, and that answer's text.
fn assert_one_write(
    case: &hegel::TestCase,
    workspace: WorkspaceId,
    done: DoneAnswer,
    operation: WorkspaceOperation,
    call: impl FnOnce(LinkToolOperations, Option<RequestId>) -> LinkToolOutput,
) {
    // Arrange
    let requested = draw_requested(case);
    let (clock_millis, clock) = draw_clock(case);
    let echo: RequestId = draw_id(case, "019f0000-0000-7000-8008");
    let mut answers = write_answers(&draw_id(case, "019f0000-0000-7000-8011"), &echo);
    answers[0] = (
        Ok(CentralSubmission::Answered(workspace_reply(done.answer))),
        true,
    );
    let (answer, success) = pick(case, answers);
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));

    // Act
    let output = call(link_tools_at(port.clone(), clock), requested.clone());

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation,
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, done.text);
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

fn draw_name(case: &hegel::TestCase) -> ResourceName {
    let name = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(40),
    );
    ResourceName::try_from(name).unwrap()
}

fn draw_issue_title(case: &hegel::TestCase) -> IssueTitle {
    let title = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz .")
            .min_size(1)
            .max_size(60),
    );
    IssueTitle::try_from(format!("i{title}")).unwrap()
}

/// A replacement description, or none to keep the item's own.
fn draw_description(case: &hegel::TestCase) -> Option<RequiredDescription> {
    case.draw(gs::booleans()).then(|| {
        let text = case.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz ")
                .min_size(0)
                .max_size(80),
        );
        RequiredDescription::try_from(format!("d{text}")).unwrap()
    })
}

fn draw_status(case: &hegel::TestCase) -> WorkStatus {
    let statuses = [
        WorkStatus::Backlog,
        WorkStatus::Open,
        WorkStatus::OnHold,
        WorkStatus::Closed,
    ];
    statuses[case.draw(gs::integers::<usize>().min_value(0).max_value(3))]
}

/// A status write is either applied or already in that state; both are done answers.
fn draw_status_answer(case: &hegel::TestCase, kind: &str, id: &str) -> DoneAnswer {
    if case.draw(gs::booleans()) {
        changed("updated", kind, id)
    } else {
        unchanged(kind, id)
    }
}

#[hegel::test(test_cases = 100)]
fn area_update_submits_one_update_area_keeping_an_omitted_description(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area: AreaId = draw_id(&case, "019f0000-0000-7000-8020");
    let name = draw_name(&case);
    let description = draw_description(&case);
    assert_one_write(
        &case,
        workspace.clone(),
        changed("updated", "area", area.as_str()),
        WorkspaceOperation::UpdateArea {
            area_id: area.clone(),
            name: name.clone(),
            description: description.clone().map(Description::from),
        },
        |tools, request_id| {
            run(tools.update_area(AreaUpdateArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                area_id: area,
                name,
                description,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn area_archive_submits_one_archive_area(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area: AreaId = draw_id(&case, "019f0000-0000-7000-8020");
    assert_one_write(
        &case,
        workspace.clone(),
        changed("updated", "area", area.as_str()),
        WorkspaceOperation::ArchiveArea {
            area_id: area.clone(),
        },
        |tools, request_id| {
            run(tools.archive_area(AreaArchiveArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                area_id: area,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn project_update_submits_one_update_project_keeping_an_omitted_description(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
    let title = draw_name(&case);
    let description = draw_description(&case);
    assert_one_write(
        &case,
        workspace.clone(),
        changed("updated", "project", project.as_str()),
        WorkspaceOperation::UpdateProject {
            project_id: project.clone(),
            title: title.clone(),
            description: description.clone().map(Description::from),
        },
        |tools, request_id| {
            run(tools.update_project(ProjectUpdateArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                project_id: project,
                title,
                description,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn project_set_status_submits_one_set_project_status(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
    let status = draw_status(&case);
    let done = draw_status_answer(&case, "project", project.as_str());
    assert_one_write(
        &case,
        workspace.clone(),
        done,
        WorkspaceOperation::SetProjectStatus {
            project_id: project.clone(),
            status,
        },
        |tools, request_id| {
            run(tools.set_project_status(ProjectSetStatusArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                project_id: project,
                status,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn deliverable_create_submits_one_create_deliverable_in_the_project(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
    let deliverable: DeliverableId = draw_id(&case, "019f0000-0000-7000-8023");
    let title = draw_name(&case);
    assert_one_write(
        &case,
        workspace.clone(),
        changed("created", "deliverable", deliverable.as_str()),
        WorkspaceOperation::CreateDeliverable {
            project_id: project.clone(),
            title: title.clone(),
        },
        |tools, request_id| {
            run(tools.create_deliverable(DeliverableCreateArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                project_id: project,
                title,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn issue_create_submits_one_create_issue_in_the_deliverable(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let deliverable: DeliverableId = draw_id(&case, "019f0000-0000-7000-8023");
    let issue: IssueId = draw_id(&case, "019f0000-0000-7000-8024");
    let title = draw_issue_title(&case);
    assert_one_write(
        &case,
        workspace.clone(),
        changed("created", "issue", issue.as_str()),
        WorkspaceOperation::CreateIssue {
            deliverable_id: deliverable.clone(),
            title: title.clone(),
        },
        |tools, request_id| {
            run(tools.create_issue(IssueCreateArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                deliverable_id: deliverable,
                title,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn issue_update_submits_one_update_issue(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let issue: IssueId = draw_id(&case, "019f0000-0000-7000-8024");
    let title = draw_issue_title(&case);
    assert_one_write(
        &case,
        workspace.clone(),
        changed("updated", "issue", issue.as_str()),
        WorkspaceOperation::UpdateIssue {
            issue_id: issue.clone(),
            title: title.clone(),
        },
        |tools, request_id| {
            run(tools.update_issue(IssueUpdateArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                issue_id: issue,
                title,
                request_id,
            }))
        },
    );
}

#[hegel::test(test_cases = 100)]
fn issue_set_status_submits_one_set_issue_status(case: hegel::TestCase) {
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let issue: IssueId = draw_id(&case, "019f0000-0000-7000-8024");
    let status = draw_status(&case);
    let done = draw_status_answer(&case, "issue", issue.as_str());
    assert_one_write(
        &case,
        workspace.clone(),
        done,
        WorkspaceOperation::SetIssueStatus {
            issue_id: issue.clone(),
            status,
        },
        |tools, request_id| {
            run(tools.set_issue_status(IssueSetStatusArguments {
                caller_session_id: CALLER.parse().unwrap(),
                workspace_id: workspace,
                issue_id: issue,
                status,
                request_id,
            }))
        },
    );
}

/// Each of the eight writes, for an unknown caller and without a request ID.
async fn every_board_write(tools: &LinkToolOperations) -> Vec<LinkToolOutput> {
    let caller = || "someone-else".parse().unwrap();
    let workspace = || "019a0000-0000-7000-8000-000000000081".parse().unwrap();
    let id = "019a0000-0000-7000-8000-000000000082";
    let name = || ResourceName::try_from("Releases".to_owned()).unwrap();
    let title = || IssueTitle::try_from("Ship it".to_owned()).unwrap();
    vec![
        tools
            .update_area(AreaUpdateArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                area_id: id.parse().unwrap(),
                name: name(),
                description: None,
                request_id: None,
            })
            .await,
        tools
            .archive_area(AreaArchiveArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                area_id: id.parse().unwrap(),
                request_id: None,
            })
            .await,
        tools
            .update_project(ProjectUpdateArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                project_id: id.parse().unwrap(),
                title: name(),
                description: None,
                request_id: None,
            })
            .await,
        tools
            .set_project_status(ProjectSetStatusArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                project_id: id.parse().unwrap(),
                status: WorkStatus::Open,
                request_id: None,
            })
            .await,
        tools
            .create_deliverable(DeliverableCreateArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                project_id: id.parse().unwrap(),
                title: name(),
                request_id: None,
            })
            .await,
        tools
            .create_issue(IssueCreateArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                deliverable_id: id.parse().unwrap(),
                title: title(),
                request_id: None,
            })
            .await,
        tools
            .update_issue(IssueUpdateArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                issue_id: id.parse().unwrap(),
                title: title(),
                request_id: None,
            })
            .await,
        tools
            .set_issue_status(IssueSetStatusArguments {
                caller_session_id: caller(),
                workspace_id: workspace(),
                issue_id: id.parse().unwrap(),
                status: WorkStatus::Closed,
                request_id: None,
            })
            .await,
    ]
}

#[tokio::test]
async fn a_router_that_is_not_ready_refuses_every_board_write_before_judging_the_caller() {
    // Arrange
    let not_ready = LinkRefusal::RouterNotReady {
        state: MessageFrontRefusal::NotEnrolled,
    };
    let port = Arc::new(FakeCentralToolPort::not_ready(not_ready.clone()));
    let sessions = Arc::new(CountingSessions::default());
    let tools = LinkToolOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            sessions.clone(),
        )),
        port.clone(),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );

    // Act
    let outputs = every_board_write(&tools).await;

    // Assert
    assert_eq!(outputs.len(), 8);
    for output in outputs {
        assert_eq!(
            output.result,
            LinkToolResult::Refused {
                code: not_ready.clone()
            }
        );
    }
    assert!(port.submitted().is_empty(), "nothing is submitted");
    assert_eq!(
        sessions.0.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "admission is not consulted"
    );
}

#[tokio::test]
async fn an_unknown_caller_or_an_unwired_router_sends_no_board_write() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let tools = link_tools_at(
        port.clone(),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );

    // Act
    let unknown = every_board_write(&tools).await;
    let unwired = every_board_write(&LinkToolOperations::default()).await;

    // Assert
    assert_eq!(unknown.len(), 8);
    for output in unknown {
        assert_eq!(
            output.result,
            LinkToolResult::Refused {
                code: LinkRefusal::Caller {
                    reason: central_tool_port::MessageCallerRefusal::UnknownSession
                }
            }
        );
    }
    for output in unwired {
        assert_eq!(
            output.result,
            LinkToolResult::Refused {
                code: LinkRefusal::CentralUnavailable
            }
        );
    }
    assert!(port.submitted().is_empty(), "nothing is submitted");
}
