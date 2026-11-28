use std::{
    future::{Future, ready},
    pin::Pin,
    sync::Arc,
};

use collaboration_protocol::central_tool_port::{
    CentralToolPayload, ItemRef, WorkspaceOperation, WorkspaceRequest,
};
use collaboration_protocol::link_tool_result::{
    LinkRefusal, LinkToolResult, MessageCallerRefusal, MessageFrontRefusal,
};
use collaboration_protocol::message_tools::SessionId;
use collaboration_protocol::workspace_tools::{ThreadId, ThreadShowArguments, WorkspaceId};
use serde_json::json;

use super::LinkToolOperations;
use super::test_fixture::{
    CALLER, MACHINE, admitted_caller, draw_answer, draw_id, expected_result, link_tools,
    read_answers, run,
};
use crate::FakeCentralToolPort;
use crate::collaboration_application::message_operations::{
    MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission,
};

#[hegel::test(test_cases = 100)]
fn thread_show_submits_one_show_of_the_generated_thread_and_returns_central_s_answer(
    case: hegel::TestCase,
) {
    // Arrange
    let workspace: WorkspaceId = draw_id(&case, "019f0000-0000-7000-8000");
    let thread: ThreadId = draw_id(&case, "019f0000-0000-7000-8001");
    let thread_view = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"thread","item":{
        "thread":{"threadId":thread,"areaId":"019a0000-0000-7000-8000-000000000052",
            "title":"A stored topic","creator":"019a0000-0000-7000-8000-000000000053","state":"open"},
        "me":null}}}});
    let mut answers = read_answers(
        thread_view,
        &workspace,
        json!({"kind":"thread","id":thread}),
    );
    answers.push((
        Ok(
            collaboration_protocol::central_tool_port::CentralSubmission::Answered(
                super::test_fixture::workspace_reply(
                    json!({"kind":"refused","answer":{"kind":"notMember","threadId":thread}}),
                ),
            ),
        ),
        false,
    ));
    let (answer, success, port) = draw_answer(&case, answers);
    let operations = link_tools(port.clone());
    let input = ThreadShowArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: workspace.clone(),
        thread_id: thread.clone(),
    };

    // Act
    let output = run(operations.show_thread(input));

    // Assert
    assert_eq!(
        port.submitted(),
        vec![(
            admitted_caller(),
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id: None,
                workspace_id: Some(workspace),
                operation: WorkspaceOperation::Show {
                    item: ItemRef::Thread(thread),
                },
            })
        )],
        "exactly one Show of the thread itself, with no write ID"
    );
    assert_eq!(output.result, expected_result(answer));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        assert!(
            output
                .text
                .starts_with("Thread: A stored topic\nState: open\n"),
            "{output:?}"
        );
    } else {
        assert!(output.text.len() > "Central answered.".len(), "{output:?}");
    }
}

#[tokio::test]
async fn a_caller_this_mac_cannot_admit_reaches_no_port_and_an_unwired_router_sends_nothing() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let input = |caller: &str| ThreadShowArguments {
        caller_session_id: caller.parse().unwrap(),
        workspace_id: "019a0000-0000-7000-8000-000000000054".parse().unwrap(),
        thread_id: "019a0000-0000-7000-8000-000000000055".parse().unwrap(),
    };

    // Act
    let unknown = link_tools(port.clone())
        .show_thread(input("someone-else"))
        .await;
    let unwired = LinkToolOperations::default()
        .show_thread(input(CALLER))
        .await;

    // Assert
    assert_eq!(
        unknown.result,
        LinkToolResult::Refused {
            code: LinkRefusal::Caller {
                reason: MessageCallerRefusal::UnknownSession
            }
        }
    );
    assert_eq!(
        unwired.result,
        LinkToolResult::Refused {
            code: LinkRefusal::CentralUnavailable
        }
    );
    assert!(port.submitted().is_empty());
}

/// Counts every caller lookup, so a test can show admission was never consulted.
#[derive(Default)]
struct CountingSessions(std::sync::atomic::AtomicUsize);

impl MessageSessionDirectory for CountingSessions {
    fn lookup<'lookup>(
        &'lookup self,
        _session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(ready(MessageSessionPresence::UnknownSession))
    }
}

#[tokio::test]
async fn a_router_that_is_not_ready_says_so_before_judging_the_caller() {
    // Arrange
    let not_ready = LinkRefusal::RouterNotReady {
        state: MessageFrontRefusal::NotEnrolled,
    };
    let port = Arc::new(FakeCentralToolPort::not_ready(not_ready.clone()));
    let sessions = Arc::new(CountingSessions::default());
    let operations = LinkToolOperations::new(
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
    let output = operations
        .show_thread(ThreadShowArguments {
            caller_session_id: "someone-else".parse().unwrap(),
            workspace_id: "019a0000-0000-7000-8000-000000000054".parse().unwrap(),
            thread_id: "019a0000-0000-7000-8000-000000000055".parse().unwrap(),
        })
        .await;

    // Assert
    assert_eq!(output.result, LinkToolResult::Refused { code: not_ready });
    assert!(port.submitted().is_empty(), "nothing is submitted");
    assert_eq!(
        sessions.0.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "admission is not consulted"
    );
}
