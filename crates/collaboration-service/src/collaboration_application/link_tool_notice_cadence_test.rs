//! `notice_cadence_set`: one immediate Central mail write carrying the caller's own request ID
//! unchanged, or a fresh UUIDv7 stamped from the injected clock; Central's answer is returned
//! unchanged, and a Router that is not ready refuses before the caller is judged.
use std::sync::Arc;
use std::sync::atomic::Ordering;

use central_tool_port::{
    CentralMailAnswer, CentralMailOperation, CentralMailRefusal, CentralMailRequest,
    CentralMailResult, CentralSubmission, CentralToolPayload, LinkRefusal, MessageCallerRefusal,
    MessageFrontRefusal, ReplyPayload, RequestId,
};
use hegel::generators as gs;
use router_clock::ManualClock;
use switchboard_coordination_ports::notice_tools::{NoticeCadence, NoticeCadenceSetArguments};
use switchboard_workspace_ports::link_tool_result::LinkToolResult;

use super::LinkToolOperations;
use super::test_fixture::{
    CALLER, MACHINE, ScriptedAnswer, admitted_caller, draw_id, expected_result, link_tools_at,
    non_success_text, run,
};
use super::tests::CountingSessions;
use super::write_tests::{assert_write_id, draw_clock, draw_requested, pick};
use crate::FakeCentralToolPort;
use crate::collaboration_application::message_operations::V0MessageAdmission;

fn draw_cadence(case: &hegel::TestCase) -> NoticeCadence {
    [NoticeCadence::M15, NoticeCadence::M25, NoticeCadence::M55]
        [case.draw(gs::integers::<usize>().min_value(0).max_value(2))]
}

fn mail(result: CentralMailResult) -> ScriptedAnswer {
    Ok(CentralSubmission::Answered(ReplyPayload::Mail(result)))
}

/// Central's applied cadence, then every way the write can fail, each with whether an agent
/// should see it as a success.
fn cadence_answers(cadence: NoticeCadence, echo: &RequestId) -> Vec<(ScriptedAnswer, bool)> {
    vec![
        (
            mail(CentralMailResult::Done(
                CentralMailAnswer::NoticeCadenceSet { cadence },
            )),
            true,
        ),
        (
            mail(CentralMailResult::Refused(CentralMailRefusal::NotSession)),
            false,
        ),
        (mail(CentralMailResult::Conflict), false),
        (mail(CentralMailResult::OutcomeUnknown), false),
        (mail(CentralMailResult::CentralUnavailable), false),
        (
            Ok(CentralSubmission::Uncertain {
                request_id: echo.clone(),
            }),
            false,
        ),
        (Err(LinkRefusal::RequestIdConflict), false),
        (Err(LinkRefusal::CentralUnavailable), false),
    ]
}

#[hegel::test(test_cases = 100)]
fn notice_cadence_set_submits_one_set_notice_cadence_under_the_right_id(case: hegel::TestCase) {
    // Arrange
    let cadence = draw_cadence(&case);
    let requested = draw_requested(&case);
    let (clock_millis, clock) = draw_clock(&case);
    let echo: RequestId = draw_id(&case, "019f0000-0000-7000-8008");
    let (answer, success) = pick(&case, cadence_answers(cadence, &echo));
    let port = Arc::new(FakeCentralToolPort::answering([answer.clone()]));
    let input = NoticeCadenceSetArguments {
        caller_session_id: CALLER.parse().unwrap(),
        cadence,
        request_id: requested.clone(),
    };

    // Act
    let output = run(link_tools_at(port.clone(), clock).set_notice_cadence(input));

    // Assert
    let mut submitted = port.submitted();
    assert_eq!(submitted.len(), 1, "exactly one request: {submitted:?}");
    let (caller, payload) = submitted.remove(0);
    assert_eq!(caller, admitted_caller());
    let CentralToolPayload::Mail(CentralMailRequest {
        request_id: sent,
        operation,
    }) = payload
    else {
        panic!("a mail write: {payload:?}");
    };
    assert_write_id(&sent, requested.as_ref(), clock_millis);
    assert_eq!(
        operation,
        CentralMailOperation::SetNoticeCadence { cadence }
    );
    assert_eq!(output.result, expected_result(answer.clone()));
    assert_eq!(output.result.succeeded(), success, "{output:?}");
    if success {
        let words = match cadence {
            NoticeCadence::M15 => "m15. Central writes your board notices every 15 minutes.",
            NoticeCadence::M25 => "m25. Central writes your board notices every 25 minutes.",
            NoticeCadence::M55 => "m55. Central writes your board notices every 55 minutes.",
        };
        assert_eq!(output.text, format!("Notice cadence set: {words}"));
    } else {
        assert_eq!(output.text, non_success_text(&answer), "{output:?}");
    }
}

#[tokio::test]
async fn a_router_that_is_not_ready_refuses_before_judging_the_caller() {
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
        Arc::new(ManualClock::new("2026-11-28T12:00:00Z".parse().unwrap())),
    );

    // Act
    let output = tools
        .set_notice_cadence(NoticeCadenceSetArguments {
            caller_session_id: "someone-else".parse().unwrap(),
            cadence: NoticeCadence::M25,
            request_id: None,
        })
        .await;

    // Assert
    assert_eq!(output.result, LinkToolResult::Refused { code: not_ready });
    assert!(port.submitted().is_empty(), "nothing is submitted");
    assert_eq!(
        sessions.0.load(Ordering::SeqCst),
        0,
        "admission is not consulted"
    );
}

#[tokio::test]
async fn an_unknown_caller_an_unwired_router_or_an_unstampable_clock_sends_nothing() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let at = |instant: &str| Arc::new(ManualClock::new(instant.parse().unwrap()));
    let input = |caller: &str| NoticeCadenceSetArguments {
        caller_session_id: caller.parse().unwrap(),
        cadence: NoticeCadence::M55,
        request_id: None,
    };

    // Act
    let unknown = link_tools_at(port.clone(), at("2026-11-28T12:00:00Z"))
        .set_notice_cadence(input("someone-else"))
        .await;
    let unwired = LinkToolOperations::default()
        .set_notice_cadence(input(CALLER))
        .await;
    let before_1970 = link_tools_at(port.clone(), at("1969-12-31T23:59:59Z"))
        .set_notice_cadence(input(CALLER))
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
    assert_eq!(
        before_1970.result,
        LinkToolResult::Refused {
            code: LinkRefusal::RequestIdUnavailable
        }
    );
    assert!(port.submitted().is_empty(), "nothing is submitted");
}
