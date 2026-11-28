//! `request_status` (#16): one status read of the admitted caller's own write, in the
//! workspace it names or else the organization, returned unchanged with its wording.
use std::sync::Arc;

use collaboration_protocol::central_tool_port::{RequestId, RequestScope};
use collaboration_protocol::link_tool_result::{
    LinkRefusal, LinkToolResult, MessageCallerRefusal, MessageFrontRefusal,
};
use collaboration_protocol::outgoing_write_tools::{
    MessageWriteRefusal, RequestEndReason, RequestStatus, RequestStatusArguments,
};
use collaboration_protocol::workspace_tools::WorkspaceId;
use hegel::generators as gs;
use serde_json::json;

use super::test_fixture::{CALLER, admitted_caller, draw_id, link_tools, run, workspace_reply};
use crate::{FakeCentralToolPort, RecordedStatusRead, ScriptedStatusOutcome};

/// Every status the port can report, each with whether an agent should see it as a success.
fn statuses() -> Vec<(ScriptedStatusOutcome, bool)> {
    vec![
        (
            Ok(RequestStatus::InOutbox {
                flush_at: "2026-11-28T12:01:00Z".parse().unwrap(),
            }),
            true,
        ),
        (Ok(RequestStatus::Sent), true),
        (
            Ok(RequestStatus::Answered {
                reply: workspace_reply(json!({"kind":"done","answer":{"kind":"created",
                    "item":{"kind":"post","id":"019a0000-0000-7000-8000-000000000091"},
                    "position":12}})),
            }),
            true,
        ),
        (
            Ok(RequestStatus::Refused {
                reason: MessageWriteRefusal::RequestIdConflict,
            }),
            true,
        ),
        (
            Ok(RequestStatus::Ended {
                reason: RequestEndReason::NotConfirmedWithin15Minutes,
            }),
            true,
        ),
        (Ok(RequestStatus::NotFound), true),
        (Ok(RequestStatus::StatusUnavailable), false),
        (Err(LinkRefusal::CentralUnavailable), false),
        (
            Err(LinkRefusal::RouterNotReady {
                state: MessageFrontRefusal::Restarting,
            }),
            false,
        ),
    ]
}

#[hegel::test(test_cases = 100)]
fn request_status_reads_the_caller_s_write_in_the_named_scope_and_returns_it_unchanged(
    case: hegel::TestCase,
) {
    // Arrange
    let request: RequestId = draw_id(&case, "019f0000-0000-7000-8020");
    let workspace: Option<WorkspaceId> = case
        .draw(gs::booleans())
        .then(|| draw_id(&case, "019f0000-0000-7000-8021"));
    let all = statuses();
    let pick = case.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(all.len() - 1),
    );
    let (status, success) = all.into_iter().nth(pick).unwrap();
    let port = Arc::new(FakeCentralToolPort::default().with_statuses([status.clone()]));
    let input = RequestStatusArguments {
        caller_session_id: CALLER.parse().unwrap(),
        request_id: request.clone(),
        workspace_id: workspace.clone(),
    };

    // Act
    let output = run(link_tools(port.clone()).request_status(input));

    // Assert
    let scope = workspace.map_or(RequestScope::Organization, RequestScope::Workspace);
    assert_eq!(
        port.status_reads(),
        vec![RecordedStatusRead {
            caller: admitted_caller(),
            request_id: request.clone(),
            scope,
        }]
    );
    assert!(port.submitted().is_empty(), "a status read submits nothing");
    let expected = match status {
        Ok(status) => LinkToolResult::Status {
            request_id: request.clone(),
            status,
        },
        Err(code) => LinkToolResult::Refused { code },
    };
    assert_eq!(output.result, expected);
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    assert_eq!(output.own_pending_posts, None);
}

#[test]
fn not_found_and_unavailable_are_worded_apart_and_each_names_the_request() {
    // Arrange
    let request: RequestId = "019a0000-0000-7000-8000-000000000092".parse().unwrap();
    let port = Arc::new(FakeCentralToolPort::default().with_statuses([
        Ok(RequestStatus::NotFound),
        Ok(RequestStatus::StatusUnavailable),
        Ok(RequestStatus::InOutbox {
            flush_at: "2026-11-28T12:01:00Z".parse().unwrap(),
        }),
    ]));
    let tools = link_tools(port);
    let input = || RequestStatusArguments {
        caller_session_id: CALLER.parse().unwrap(),
        request_id: request.clone(),
        workspace_id: None,
    };

    // Act
    let not_found = run(tools.request_status(input()));
    let unavailable = run(tools.request_status(input()));
    let in_outbox = run(tools.request_status(input()));

    // Assert
    assert_eq!(
        not_found.text,
        format!(
            "Not found: you have no write with request {request} in this scope. Check the requestId; pass workspaceId for a workspace write and omit it for a direct message."
        )
    );
    assert_eq!(
        unavailable.text,
        format!(
            "Status unavailable: the Router could not read request {request}'s status now; this says nothing about whether it exists. Try again shortly."
        )
    );
    assert_eq!(
        in_outbox.text,
        format!(
            "Request {request} is in this Mac's outbox; it leaves at 2026-11-28T12:01:00+00:00."
        )
    );
}

#[test]
fn readiness_then_the_caller_are_checked_before_any_status_read() {
    // Arrange
    let not_ready = Arc::new(FakeCentralToolPort::not_ready(
        LinkRefusal::RouterNotReady {
            state: MessageFrontRefusal::NotEnrolled,
        },
    ));
    let admitting = Arc::new(FakeCentralToolPort::default());
    let input = |caller: &str| RequestStatusArguments {
        caller_session_id: caller.parse().unwrap(),
        request_id: "019a0000-0000-7000-8000-000000000093".parse().unwrap(),
        workspace_id: None,
    };

    // Act
    let unready = run(link_tools(not_ready.clone()).request_status(input("someone-else")));
    let unknown = run(link_tools(admitting.clone()).request_status(input("someone-else")));

    // Assert
    assert_eq!(
        unready.result,
        LinkToolResult::Refused {
            code: LinkRefusal::RouterNotReady {
                state: MessageFrontRefusal::NotEnrolled
            }
        },
        "an unready Router does not judge the caller"
    );
    assert_eq!(
        unknown.result,
        LinkToolResult::Refused {
            code: LinkRefusal::Caller {
                reason: MessageCallerRefusal::UnknownSession
            }
        }
    );
    assert!(not_ready.status_reads().is_empty());
    assert!(admitting.status_reads().is_empty());
}
