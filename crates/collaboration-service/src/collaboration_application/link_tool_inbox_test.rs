//! `inbox_fetch` and `inbox_acknowledge`: one Inbox read of the workspace's unread changes,
//! and one MarkRead of the inbox or a thread, each worded with every change kind Central keeps.
use std::sync::Arc;

use central_tool_port::{
    CentralSubmission, CentralToolPayload, RequestId, WorkspaceOperation, WorkspaceRequest,
};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::inbox_tools::{
    ChangePosition, InboxAcknowledgeArguments, InboxFetchArguments, PageLimit, ReadScope,
};
use switchboard_workspace_ports::workspace_tools::{ThreadId, WorkspaceId};

use super::test_fixture::{
    CALLER, admitted_caller, draw_answer, draw_id, expected_result, link_tools, read_answers, run,
    workspace_reply,
};
use crate::FakeCentralToolPort;

const ACTOR: &str = "019a0000-0000-7000-8000-0000000000a1";
const MEMBER: &str = "019a0000-0000-7000-8000-0000000000a2";
const THREAD: &str = "019a0000-0000-7000-8000-0000000000a3";
const AREA: &str = "019a0000-0000-7000-8000-0000000000a4";

fn thread_view() -> Value {
    json!({"kind":"thread","item":{"thread":{"threadId":THREAD,"areaId":AREA,
        "title":"Release","creator":ACTOR,"state":"open"},"me":null,"observed_through":0}})
}

/// One inbox entry per change kind Central reports, with the wording each must read as.
fn every_change_kind() -> Vec<(Value, String)> {
    let member = |kind: &str| json!({"kind":kind,"member":MEMBER});
    let role = |kind: &str, role: &str| json!({"kind":kind,"holder":MEMBER,"role":role});
    [
        (json!({"kind":"created"}), "created".to_owned()),
        (json!({"kind":"updated"}), "updated".to_owned()),
        (json!({"kind":"removed"}), "removed".to_owned()),
        (json!({"kind":"posted"}), "posted to".to_owned()),
        (json!({"kind":"resolved"}), "resolved".to_owned()),
        (
            json!({"kind":"stateChanged"}),
            "changed the state of".to_owned(),
        ),
        (member("joined"), "Unknown actor joined".to_owned()),
        (member("left"), "Unknown actor left".to_owned()),
        (
            member("notificationsOff"),
            "Unknown actor turned notifications off for".to_owned(),
        ),
        (
            member("notificationsOn"),
            "Unknown actor turned notifications on for".to_owned(),
        ),
        (
            role("projectRoleGranted", "lead"),
            "Unknown actor was granted lead on".to_owned(),
        ),
        (
            role("projectRoleEnded", "advisor"),
            "Unknown actor no longer holds advisor on".to_owned(),
        ),
        (
            role("deliverableRoleGranted", "verifier"),
            "Unknown actor was granted verifier on".to_owned(),
        ),
        (
            role("deliverableRoleEnded", "reviewer"),
            "Unknown actor no longer holds reviewer on".to_owned(),
        ),
    ]
    .into_iter()
    .collect()
}

#[test]
fn every_change_kind_central_keeps_is_listed_and_worded() {
    // Arrange
    let kinds = every_change_kind();
    let entries = kinds
        .iter()
        .enumerate()
        .map(|(index, (event, _))| {
            json!({"position":index + 1,"change":{"changeId":format!("019a0000-0000-7000-8000-0000000001{index:02x}"),
                "position":index + 1,"item":{"kind":"thread","id":THREAD},"actor":ACTOR,"event":event},
                "item":thread_view()})
        })
        .collect::<Vec<_>>();
    let page = json!({"kind":"done","answer":{"kind":"inbox","entries":entries,
        "nextAfterPosition":14,"readThrough":0}});
    let port = Arc::new(FakeCentralToolPort::answering([Ok(
        CentralSubmission::Answered(workspace_reply(page)),
    )]));
    let input = InboxFetchArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: "019a0000-0000-7000-8000-0000000000a5".parse().unwrap(),
        after: None,
        limit: PageLimit::try_from(20).unwrap(),
        thread_id: None,
    };

    // Act
    let output = run(link_tools(port).fetch_inbox(input));

    // Assert
    assert!(output.result.succeeded(), "{output:?}");
    assert!(
        output
            .text
            .starts_with("Unread changes on this page: 14\n\n"),
        "{}",
        output.text
    );
    for (index, (_, wording)) in kinds.iter().enumerate() {
        let line = format!(
            "Change {}: {wording} thread {THREAD} by Unknown actor\nThread: Release",
            index + 1
        );
        assert!(
            output.text.contains(&line),
            "missing {line:?} in {}",
            output.text
        );
    }
    assert!(
        output
            .text
            .ends_with("You have read through change 0\n\nMore unread changes: pass after 14"),
        "{}",
        output.text
    );
}

#[hegel::test(test_cases = 100)]
fn inbox_fetch_submits_one_inbox_read_in_its_scope_from_the_given_position(case: hegel::TestCase) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8040");
    let thread_id: Option<ThreadId> = case
        .draw(gs::booleans())
        .then(|| draw_id(&case, "019f0000-0000-7000-8042"));
    let after = case.draw(gs::booleans()).then(|| {
        ChangePosition::try_from(case.draw(gs::integers::<u64>().min_value(0).max_value(1_000_000)))
            .unwrap()
    });
    let limit = PageLimit::try_from(case.draw(gs::integers::<u16>().min_value(1))).unwrap();
    let done = json!({"kind":"done","answer":{"kind":"inbox","entries":[],
        "nextAfterPosition":null,"readThrough":3}});
    let answers = read_answers(done, &workspace, json!({"kind":"workspace","id":workspace}));
    let (answer, success, port) = draw_answer(&case, answers);
    let input = InboxFetchArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        after,
        limit,
        thread_id: thread_id.clone(),
    };

    // Act
    let output = run(link_tools(port.clone()).fetch_inbox(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: None,
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::Inbox {
                    after,
                    limit,
                    thread_id
                },
            })
        )],
        "exactly one Inbox read, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert_eq!(
            output.text,
            "Unread changes on this page: 0\n\nYou have read through change 3\n\nNo more unread changes"
        );
    }
}

#[hegel::test(test_cases = 100)]
fn inbox_acknowledge_marks_the_inbox_or_one_thread_through_the_given_position(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8040");
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8041");
    let scope = if case.draw(gs::booleans()) {
        ReadScope::Inbox
    } else {
        ReadScope::Thread {
            thread_id: thread.clone(),
        }
    };
    let through =
        ChangePosition::try_from(case.draw(gs::integers::<u64>().max_value(1_000_000))).unwrap();
    let request: RequestId = draw_id(&case, "019f0000-0000-7000-8042");
    let marked = json!({"kind":"done","answer":{"kind":"marked","scope":scope,"through":through}});
    let port = Arc::new(FakeCentralToolPort::answering([Ok(
        CentralSubmission::Answered(workspace_reply(marked)),
    )]));
    let input = InboxAcknowledgeArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        scope: scope.clone(),
        through,
        request_id: Some(request.clone()),
    };

    // Act
    let output = run(link_tools(port.clone()).acknowledge_inbox(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: Some(request),
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::MarkRead {
                    scope: scope.clone(),
                    through,
                },
            })
        )],
        "exactly one MarkRead under the caller's request ID"
    );
    assert!(output.result.succeeded(), "{output:?}");
    let expected = match scope {
        ReadScope::Inbox => format!("Marked read: your inbox through change {}", through.get()),
        ReadScope::Thread { .. } => {
            format!(
                "Marked read: thread {thread} through change {}",
                through.get()
            )
        }
    };
    assert_eq!(output.text, expected);
}
