//! `thread_resolve`, `thread_leave` and `thread_post`: each is one write carrying the caller's
//! own request ID unchanged, or a fresh UUIDv7 stamped from the injected clock.
use std::sync::Arc;

use central_tool_port::{
    CentralSubmission, CentralToolPayload, LinkRefusal, RequestId, WorkspaceOperation,
    WorkspaceRequest,
};
use hegel::generators as gs;
use router_clock::ManualClock;
use serde_json::json;
use switchboard_workspace_ports::link_tool_result::LinkToolResult;
use switchboard_workspace_ports::thread_write_tools::{
    Addressee, AreaId, MemberRole, PostText, ResourceName, ThreadCreateArguments,
    ThreadJoinArguments, ThreadLeaveArguments, ThreadPostArguments, ThreadResolveArguments,
};
use switchboard_workspace_ports::workspace_tools::{ThreadId, WorkspaceId};

use super::test_fixture::{
    CALLER, ScriptedAnswer, admitted_caller, draw_id, expected_result, link_tools_at, run,
    workspace_reply,
};
use crate::FakeCentralToolPort;

/// Central's applied write, then every way a write can fail, each with whether an agent should
/// see it as a success.
pub(super) fn write_answers(thread: &ThreadId, request: &RequestId) -> Vec<(ScriptedAnswer, bool)> {
    let answered = |result| Ok(CentralSubmission::Answered(workspace_reply(result)));
    vec![
        (
            answered(json!({"kind":"done","answer":{"kind":"updated",
                "item":{"kind":"thread","id":thread},"position":5}})),
            true,
        ),
        (
            answered(json!({"kind":"refused","answer":{"kind":"notMember","threadId":thread}})),
            false,
        ),
        (
            answered(json!({"kind":"refused","answer":{"kind":"requestIdReused"}})),
            false,
        ),
        (answered(json!({"kind":"conflict"})), false),
        (answered(json!({"kind":"outcomeUnknown"})), false),
        (
            Ok(CentralSubmission::Uncertain {
                request_id: request.clone(),
            }),
            false,
        ),
        (Err(LinkRefusal::RequestIdConflict), false),
        (Err(LinkRefusal::CentralUnavailable), false),
    ]
}

/// A drawn instant a UUIDv7 can hold, in whole milliseconds, and a clock reading it.
pub(super) fn draw_clock(case: &hegel::TestCase) -> (u64, Arc<ManualClock>) {
    let millis = case.draw(
        gs::integers::<u64>()
            .min_value(0)
            .max_value(253_402_300_799_999),
    );
    let at = chrono::DateTime::from_timestamp_millis(i64::try_from(millis).unwrap()).unwrap();
    (millis, Arc::new(ManualClock::new(at)))
}

/// The one request the port received, split into its write ID and the rest.
pub(super) fn submitted_write(port: &FakeCentralToolPort) -> (RequestId, CentralToolPayload) {
    let mut submitted = port.submitted();
    assert_eq!(submitted.len(), 1, "exactly one request: {submitted:?}");
    let (caller, payload) = submitted.remove(0);
    assert_eq!(caller, admitted_caller());
    let CentralToolPayload::Workspace(request) = &payload else {
        panic!("a workspace write: {payload:?}");
    };
    (request.request_id.clone().unwrap(), payload)
}

/// The caller's ID passes unchanged; without one, the minted ID is a UUIDv7 stamped at the
/// clock's instant.
pub(super) fn assert_write_id(sent: &RequestId, requested: Option<&RequestId>, clock_millis: u64) {
    match requested {
        Some(requested) => assert_eq!(sent, requested, "the caller's request ID, unchanged"),
        None => {
            let minted = uuid::Uuid::parse_str(sent.as_str()).unwrap();
            assert_eq!(minted.get_version_num(), 7, "{sent}");
            let (seconds, nanos) = minted.get_timestamp().unwrap().to_unix();
            assert_eq!(
                seconds * 1_000 + u64::from(nanos / 1_000_000),
                clock_millis,
                "stamped from the injected clock"
            );
        }
    }
}

pub(super) fn draw_requested(case: &hegel::TestCase) -> Option<RequestId> {
    case.draw(gs::booleans())
        .then(|| draw_id(case, "019f0000-0000-7000-8007"))
}

pub(super) fn pick(
    case: &hegel::TestCase,
    answers: Vec<(ScriptedAnswer, bool)>,
) -> (ScriptedAnswer, bool) {
    let index = case.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(answers.len() - 1),
    );
    answers.into_iter().nth(index).unwrap()
}

#[hegel::test(test_cases = 100)]
fn thread_resolve_submits_one_resolve_with_the_reason_as_closing_post_under_the_right_id(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8001");
    let reason = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz .")
            .min_size(1)
            .max_size(80),
    );
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let (answer, success) = pick(&case, write_answers(&thread, &echo));
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = ThreadResolveArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        thread_id: thread.clone(),
        reason: PostText::try_from(reason.clone()).unwrap(),
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).resolve_thread(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::ResolveThread {
                thread_id: thread.clone(),
                closing_post: Some(PostText::try_from(reason).unwrap()),
            },
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, format!("Updated: thread {thread}\nChange: 5"));
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn thread_leave_submits_one_leave_under_the_right_id(case: hegel::TestCase) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8001");
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let (answer, success) = pick(&case, write_answers(&thread, &echo));
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = ThreadLeaveArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        thread_id: thread.clone(),
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).leave_thread(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::LeaveThread {
                thread_id: thread.clone(),
            },
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, format!("Updated: thread {thread}\nChange: 5"));
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

#[hegel::test(test_cases = 100)]
fn thread_post_submits_one_post_under_the_right_id_and_reports_its_outbox_mark(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8001");
    let text = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz .")
            .min_size(1)
            .max_size(80),
    );
    let addressees: Vec<Addressee> = if case.draw(gs::booleans()) {
        vec![Addressee::Actor {
            actor_identity_id: draw_id(&case, "019f0000-0000-7000-8009"),
        }]
    } else {
        vec![]
    };
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let flush_at = "2026-11-28T12:01:00Z".parse().unwrap();
    let mut answers = write_answers(&thread, &echo);
    answers.push((
        Ok(CentralSubmission::InOutbox {
            request_id: echo.clone(),
            flush_at,
        }),
        true,
    ));
    let (answer, success) = pick(&case, answers);
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = ThreadPostArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        thread_id: thread.clone(),
        body: PostText::try_from(text.clone()).unwrap(),
        addressees: addressees.clone(),
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).post_to_thread(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::ThreadPost {
                thread_id: thread,
                body: PostText::try_from(text).unwrap(),
                addressees,
            },
        })
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if matches!(answer, Ok(CentralSubmission::InOutbox { .. })) {
        assert_eq!(
            output.text,
            format!(
                "In outbox as request {echo}; it leaves this Mac at 2026-11-28T12:01:00+00:00. Check it with request_status."
            )
        );
    }
}

#[hegel::test(test_cases = 100)]
fn thread_create_submits_one_create_in_the_area_with_its_first_post_under_the_right_id(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area: AreaId = draw_id(&case, "019f0000-0000-7000-8010");
    let title = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(40),
    );
    let text = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz .")
            .min_size(1)
            .max_size(80),
    );
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8011");
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let mut answers = write_answers(&thread, &echo);
    answers[0] = (
        Ok(CentralSubmission::Answered(workspace_reply(
            json!({"kind":"done","answer":{"kind":"created",
                "item":{"kind":"thread","id":thread},"position":5}}),
        ))),
        true,
    );
    let (answer, success) = pick(&case, answers);
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = ThreadCreateArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        area_id: area.clone(),
        title: ResourceName::try_from(title.clone()).unwrap(),
        body: PostText::try_from(text.clone()).unwrap(),
        addressees: vec![],
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).create_thread(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::CreateThread {
                area_id: area,
                title: ResourceName::try_from(title).unwrap(),
                body: PostText::try_from(text).unwrap(),
                addressees: vec![],
            },
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, format!("Created: thread {thread}\nChange: 5"));
    }
}

#[hegel::test(test_cases = 100)]
fn thread_join_submits_one_join_in_the_chosen_role_under_the_right_id(case: hegel::TestCase) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8001");
    let role = if case.draw(gs::booleans()) {
        MemberRole::Participant
    } else {
        MemberRole::Observer
    };
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let (answer, success) = pick(&case, write_answers(&thread, &echo));
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = ThreadJoinArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        thread_id: thread.clone(),
        role,
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).join_thread(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::JoinThread {
                thread_id: thread,
                role,
            },
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
}

#[hegel::test(test_cases = 100)]
fn area_create_submits_one_create_area_under_the_right_id(case: hegel::TestCase) {
    use switchboard_workspace_ports::workspace_write_tools::{
        AreaCreateArguments, Description, RequiredDescription,
    };

    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area: AreaId = draw_id(&case, "019f0000-0000-7000-8020");
    let name = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(40),
    );
    let description = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(80),
    );
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let mut answers = write_answers(&draw_id(&case, "019f0000-0000-7000-8011"), &echo);
    answers[0] = (
        Ok(CentralSubmission::Answered(workspace_reply(
            json!({"kind":"done","answer":{"kind":"created",
                "item":{"kind":"area","id":area},"position":5}}),
        ))),
        true,
    );
    let (answer, success) = pick(&case, answers);
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = AreaCreateArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        name: ResourceName::try_from(name.clone()).unwrap(),
        description: RequiredDescription::try_from(description.clone()).unwrap(),
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).create_area(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::CreateArea {
                name: ResourceName::try_from(name).unwrap(),
                description: Description::try_from(description).unwrap(),
            },
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(output.text, format!("Created: area {area}\nChange: 5"));
    }
}

#[hegel::test(test_cases = 100)]
fn project_create_submits_one_create_project_in_the_area_under_the_right_id(case: hegel::TestCase) {
    use switchboard_workspace_ports::workspace_tools::ProjectId;
    use switchboard_workspace_ports::workspace_write_tools::{
        ActorRef, Description, ProjectCreateArguments, RequiredDescription,
    };

    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let area: AreaId = draw_id(&case, "019f0000-0000-7000-8021");
    let project: ProjectId = draw_id(&case, "019f0000-0000-7000-8022");
    let title = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(40),
    );
    let description = case.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz")
            .min_size(1)
            .max_size(80),
    );
    let lead = case.draw(gs::booleans()).then_some(ActorRef::Me);
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let mut answers = write_answers(&draw_id(&case, "019f0000-0000-7000-8011"), &echo);
    answers[0] = (
        Ok(CentralSubmission::Answered(workspace_reply(
            json!({"kind":"done","answer":{"kind":"created",
                "item":{"kind":"project","id":project},"position":6}}),
        ))),
        true,
    );
    let (answer, success) = pick(&case, answers);
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = ProjectCreateArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        area_id: area.clone(),
        title: ResourceName::try_from(title.clone()).unwrap(),
        description: RequiredDescription::try_from(description.clone()).unwrap(),
        lead: lead.clone(),
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).create_project(input));

    // Assert
    let (sent, payload) = submitted_write(&port);
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        payload,
        CentralToolPayload::Workspace(WorkspaceRequest {
            request_id: Some(sent),
            workspace_id: Some(workspace),
            operation: WorkspaceOperation::CreateProject {
                area_id: area,
                title: ResourceName::try_from(title).unwrap(),
                description: Description::try_from(description).unwrap(),
                lead,
            },
        })
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            format!("Created: project {project}\nChange: 6")
        );
    }
}

#[tokio::test]
async fn a_clock_no_uuidv7_can_hold_refuses_a_write_without_an_id_and_sends_nothing() {
    // Arrange
    let before_1970 = Arc::new(ManualClock::new("1969-12-31T23:59:59Z".parse().unwrap()));
    let port = Arc::new(FakeCentralToolPort::default());
    let leave = |request_id: Option<RequestId>| ThreadLeaveArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: "019a0000-0000-7000-8000-000000000078".parse().unwrap(),
        thread_id: "019a0000-0000-7000-8000-000000000079".parse().unwrap(),
        request_id,
    };

    // Act
    let output = link_tools_at(port.clone(), before_1970)
        .leave_thread(leave(None))
        .await;

    // Assert
    assert_eq!(
        output.result,
        LinkToolResult::Refused {
            code: LinkRefusal::RequestIdUnavailable
        }
    );
    assert!(output.text.contains("requestId"), "{}", output.text);
    assert!(port.submitted().is_empty(), "nothing is sent");
}
