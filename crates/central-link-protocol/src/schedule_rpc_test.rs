//! Tier 1: a schedule command crosses the link only with the reply that answers it. Its reply
//! must echo its subject, answer its operation and, when it fails, repeat every identity the
//! request named; a page crosses only for the page asked for, within its limit, with a
//! continuation that moves forward. Run starts and reports are covered in `run_tests`.
use super::{ScheduleCommandRpc, ScheduleReplyMismatch, ScheduleSessionCall, SessionSecret};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedDispatchError, Envelope, dispatch_correlated};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use workspace_model::s4b_schedule_wire::{
    ScheduleAnswer, ScheduleCommand, ScheduleCommandReply, ScheduleErrorClass, ScheduleErrorCode,
    ScheduleErrorStage, ScheduleNextAction, ScheduleOperationError, ScheduleResult,
};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a1";
const OTHER_ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a2";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER: &str = "019f0000-0000-7000-8000-000000000002";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn organization(id: &str) -> OrganizationId {
    serde_json::from_value(json!(id)).unwrap()
}

/// Polls a future that performs no I/O and is ready at its first poll.
fn ready<Output>(future: impl Future<Output = Output>) -> Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("a test exchange performs no I/O"),
    }
}

fn command(operation: Value) -> ScheduleCommand {
    serde_json::from_value(json!({
        "caller": {"kind": "session", "session": {"machineId": MACHINE, "sessionId": "provider/session-1"}},
        "operation": operation,
    }))
    .unwrap()
}

fn disable() -> ScheduleCommand {
    command(json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}))
}

fn disabled_answer(schedule_id: &str) -> ScheduleAnswer {
    serde_json::from_value(json!({
        "kind": "disabled", "operationId": OPERATION,
        "schedule": {
            "scheduleId": schedule_id,
            "target": {"machineId": MACHINE, "sessionId": "provider/session-1"},
            "threadOwnership": "ownThread", "timing": {"kind": "interval", "seconds": 900},
            "runTimeoutSeconds": 3600, "state": "disabled",
            "creator": {"kind": "session", "session": {"machineId": MACHINE, "sessionId": "provider/session-1"}},
            "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
            "nextDueAt": null, "endsAt": {"kind": "none"}, "updatedAt": "2030-01-01T10:00:00Z",
        },
    }))
    .unwrap()
}

fn unavailable(request: &ScheduleCommand) -> ScheduleOperationError {
    ScheduleOperationError::about(
        &request.operation,
        ScheduleErrorCode::CentralUnavailable,
        ScheduleErrorStage::Link,
        ScheduleErrorClass::BrieflyUnavailable {},
        ScheduleNextAction::RetrySameOperation,
    )
    .unwrap()
}

fn dispatch_command(
    request: ScheduleCommand,
    reply: ScheduleCommandReply,
) -> Result<ScheduleCommandReply, CorrelatedDispatchError<ScheduleReplyMismatch>> {
    ready(dispatch_correlated::<ScheduleCommandRpc, _, _>(
        &organization(ORGANIZATION),
        Envelope {
            target: organization(ORGANIZATION),
            body: authenticated(request),
        },
        |_| async { reply },
    ))
    .map(|envelope| envelope.body)
}

fn authenticated(
    request: ScheduleCommand,
) -> ScheduleSessionCall<SessionSecret, workspace_model::s4b_schedule_wire::ScheduleOperation> {
    ScheduleSessionCall {
        session_id: OPERATION.parse().unwrap(),
        secret: SessionSecret::from_bytes(&[7; 32]),
        input: request.operation,
    }
}

fn refused(
    mismatch: ScheduleReplyMismatch,
) -> Result<ScheduleCommandReply, CorrelatedDispatchError<ScheduleReplyMismatch>> {
    Err(CorrelatedDispatchError::InvalidReply(mismatch))
}

#[test]
fn a_command_reply_is_accepted_only_when_it_answers_its_request() {
    let request = disable();
    let subject = request.operation.subject();
    let reply = |result| ScheduleCommandReply {
        subject: subject.clone(),
        result,
    };

    let answered = reply(ScheduleResult::Answered(disabled_answer(SCHEDULE)));
    assert_eq!(
        dispatch_command(request.clone(), answered.clone()),
        Ok(answered)
    );
    let failed = reply(ScheduleResult::Failed(unavailable(&request)));
    assert_eq!(
        dispatch_command(request.clone(), failed.clone()),
        Ok(failed)
    );

    let other_subject =
        command(json!({"kind": "disable", "operationId": OTHER, "scheduleId": SCHEDULE}))
            .operation
            .subject();
    let mut echoes_other = reply(ScheduleResult::Answered(disabled_answer(SCHEDULE)));
    echoes_other.subject = other_subject;
    assert_eq!(
        dispatch_command(request.clone(), echoes_other),
        refused(ScheduleReplyMismatch::OtherRequest)
    );
    assert_eq!(
        dispatch_command(
            request.clone(),
            reply(ScheduleResult::Answered(disabled_answer(OTHER)))
        ),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
    let mut forgets_schedule = unavailable(&request);
    forgets_schedule.schedule_id = None;
    assert_eq!(
        dispatch_command(request, reply(ScheduleResult::Failed(forgets_schedule))),
        refused(ScheduleReplyMismatch::ErrorConcernsOtherRequest)
    );
}

fn session(name: &str) -> Value {
    json!({"machineId": MACHINE, "sessionId": name})
}

/// A listed schedule, without its instruction, targeting `target`.
fn listed_schedule(schedule_id: &str, target: &str) -> Value {
    json!({
        "scheduleId": schedule_id, "target": session(target),
        "threadOwnership": "ownThread",
        "timing": {"kind": "interval", "seconds": 900},
        "runTimeoutSeconds": 3600, "state": "active",
        "creator": {"kind": "session", "session": session("provider/a")},
        "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
        "nextDueAt": "2030-01-01T10:15:00Z", "endsAt": {"kind": "none"},
        "updatedAt": "2030-01-01T10:00:00Z",
    })
}

/// A reply to `request` carrying a schedule page with the page fields it echoes.
fn listed_reply(
    request: &ScheduleCommand,
    limit: u16,
    after_schedule_id: Option<&str>,
    schedules: Vec<Value>,
) -> ScheduleCommandReply {
    ScheduleCommandReply {
        subject: request.operation.subject(),
        result: ScheduleResult::Answered(
            serde_json::from_value(json!({
                "kind": "listed", "limit": limit, "afterScheduleId": after_schedule_id,
                "schedules": schedules, "nextAfterScheduleId": null,
            }))
            .unwrap(),
        ),
    }
}

#[test]
fn a_schedule_page_for_another_session_never_crosses_the_link() {
    // Arrange: a list of session A's schedules, answered with session B's.
    let request = command(json!({"kind": "list", "target": session("provider/a")}));
    let page =
        |target: &str| listed_reply(&request, 50, None, vec![listed_schedule(SCHEDULE, target)]);

    // Act and assert
    assert!(dispatch_command(request.clone(), page("provider/a")).is_ok());
    assert_eq!(
        dispatch_command(request.clone(), page("provider/b")),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
}

#[test]
fn a_schedule_page_for_another_page_or_beyond_its_limit_never_crosses_the_link() {
    // Arrange: a continuation after SCHEDULE, one schedule per page; ids ascend past it.
    let request = command(json!({"kind": "list", "limit": 1, "afterScheduleId": SCHEDULE}));
    let following = "019f0000-0000-7000-8000-000000000007";
    let next = "019f0000-0000-7000-8000-000000000008";

    // Act and assert: only the continuation itself, within its limit, crosses.
    let own = listed_reply(
        &request,
        1,
        Some(SCHEDULE),
        vec![listed_schedule(following, "provider/a")],
    );
    assert_eq!(dispatch_command(request.clone(), own.clone()), Ok(own));
    let first_page = listed_reply(
        &request,
        1,
        None,
        vec![listed_schedule(SCHEDULE, "provider/a")],
    );
    assert_eq!(
        dispatch_command(request.clone(), first_page),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
    let oversized = listed_reply(
        &request,
        1,
        Some(SCHEDULE),
        vec![
            listed_schedule(following, "provider/a"),
            listed_schedule(next, "provider/a"),
        ],
    );
    assert_eq!(
        dispatch_command(request, oversized),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
}

#[test]
fn a_schedule_page_whose_continuation_loops_or_rewinds_never_crosses_the_link() {
    // Arrange: a continuation after SCHEDULE, two schedules per page; ids ascend past it.
    let request = command(json!({"kind": "list", "limit": 2, "afterScheduleId": SCHEDULE}));
    let following = "019f0000-0000-7000-8000-000000000007";
    let next = "019f0000-0000-7000-8000-000000000008";
    let page = |schedules: Vec<Value>, continuation: Option<&str>| {
        let mut reply = listed_reply(&request, 2, Some(SCHEDULE), schedules);
        let ScheduleResult::Answered(listed) = &mut reply.result else {
            panic!("a schedule page is an answer");
        };
        let mut wire = serde_json::to_value(&*listed).unwrap();
        wire["nextAfterScheduleId"] = json!(continuation);
        *listed = serde_json::from_value(wire).unwrap();
        reply
    };
    let two = || {
        vec![
            listed_schedule(following, "provider/a"),
            listed_schedule(next, "provider/a"),
        ]
    };

    // Act and assert: a continuation that repeats or rewinds the page is refused at the link.
    let ahead = page(two(), Some(next));
    assert_eq!(dispatch_command(request.clone(), ahead.clone()), Ok(ahead));
    for (schedules, continuation) in [
        (vec![listed_schedule(following, "provider/a")], SCHEDULE),
        (vec![], SCHEDULE),
        (two(), following),
    ] {
        assert_eq!(
            dispatch_command(request.clone(), page(schedules, Some(continuation))),
            refused(ScheduleReplyMismatch::AnswerDoesNotFit),
            "continuation {continuation}"
        );
    }
}

#[test]
fn an_empty_page_never_leads_back_to_an_earlier_cursor_across_the_link() {
    // Arrange: an empty continuation after `later`; SCHEDULE sorts below it, `beyond` above.
    let later = "019f0000-0000-7000-8000-000000000008";
    let beyond = "019f0000-0000-7000-8000-000000000009";
    let request = command(json!({"kind": "list", "limit": 2, "afterScheduleId": later}));
    let empty_to = |next: &str| {
        let mut reply = listed_reply(&request, 2, Some(later), vec![]);
        let ScheduleResult::Answered(listed) = &mut reply.result else {
            panic!("a schedule page is an answer");
        };
        let mut wire = serde_json::to_value(&*listed).unwrap();
        wire["nextAfterScheduleId"] = json!(next);
        *listed = serde_json::from_value(wire).unwrap();
        reply
    };

    // Act and assert: an empty page may lead on, never back (after SCHEDULE led here).
    assert!(dispatch_command(request.clone(), empty_to(beyond)).is_ok());
    assert_eq!(
        dispatch_command(request.clone(), empty_to(SCHEDULE)),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
}

/// A run log page answering `request`, after `after`, listing `runs` (due runs of SCHEDULE).
fn runs_page(
    request: &ScheduleCommand,
    after: Option<&str>,
    runs: &[&str],
    next: Option<&str>,
) -> ScheduleCommandReply {
    let run = |run_id: &str| {
        json!({
            "runId": run_id, "scheduleId": SCHEDULE, "machineId": MACHINE,
            "sessionId": "provider/session-1", "state": "due", "retryCount": 0,
            "dueAt": "2030-01-01T10:00:00Z", "startedAt": null, "finishedAt": null,
            "missedReason": null, "failureSummary": null, "updatedAt": "2030-01-01T11:00:00Z",
        })
    };
    ScheduleCommandReply {
        subject: request.operation.subject(),
        result: ScheduleResult::Answered(
            serde_json::from_value(json!({
                "kind": "runsListed", "limit": 2, "afterRunId": after,
                "runs": runs.iter().map(|id| run(id)).collect::<Vec<_>>(), "nextAfterRunId": next,
            }))
            .unwrap(),
        ),
    }
}

#[test]
fn a_run_log_page_crosses_the_link_only_newest_first() {
    // Arrange: three runs, oldest to newest.
    let older = "019f0000-0000-7000-8000-0000000000a1";
    let middle = "019f0000-0000-7000-8000-0000000000b2";
    let newer = "019f0000-0000-7000-8000-0000000000c3";
    let first = command(json!({"kind": "runsList", "limit": 2}));
    let after_middle = command(json!({"kind": "runsList", "limit": 2, "afterRunId": middle}));
    let refused = || refused(ScheduleReplyMismatch::AnswerDoesNotFit);

    // Act and assert: a newest-first page crosses, and its continuation pages back to older
    // runs; an oldest-first page, or an empty page leading back to a newer run, never does.
    let newest_first = runs_page(&first, None, &[newer, middle], Some(middle));
    assert_eq!(
        dispatch_command(first.clone(), newest_first.clone()),
        Ok(newest_first)
    );
    assert_eq!(
        dispatch_command(
            first.clone(),
            runs_page(&first, None, &[middle, newer], None)
        ),
        refused()
    );
    let back_to_older = runs_page(&after_middle, Some(middle), &[], Some(older));
    assert!(dispatch_command(after_middle.clone(), back_to_older).is_ok());
    assert_eq!(
        dispatch_command(
            after_middle.clone(),
            runs_page(&after_middle, Some(middle), &[], Some(newer))
        ),
        refused()
    );
}

#[test]
fn a_command_for_another_organization_never_reaches_its_route() {
    let routed = AtomicBool::new(false);
    let request = disable();
    let reply = ScheduleCommandReply {
        subject: request.operation.subject(),
        result: ScheduleResult::Failed(unavailable(&request)),
    };
    let dispatched = ready(dispatch_correlated::<ScheduleCommandRpc, _, _>(
        &organization(ORGANIZATION),
        Envelope {
            target: organization(OTHER_ORGANIZATION),
            body: authenticated(request),
        },
        |_| async {
            routed.store(true, Ordering::SeqCst);
            reply
        },
    ));
    assert!(matches!(
        dispatched,
        Err(CorrelatedDispatchError::TargetMismatch)
    ));
    assert!(!routed.load(Ordering::SeqCst));
}

#[test]
fn schedule_link_commands_accept_only_named_session_credentials() {
    type SessionCommand =
        ScheduleSessionCall<SessionSecret, workspace_model::s4b_schedule_wire::ScheduleOperation>;
    let request = authenticated(disable());
    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(
        serde_json::from_value::<SessionCommand>(encoded.clone()).unwrap(),
        request
    );
    let debug = format!("{request:?}");
    assert!(!debug.contains("secret"));
    for invalid in [
        json!([encoded["sessionId"], encoded["secret"], encoded["input"]]),
        json!({
            "sessionId": encoded["sessionId"], "secret": encoded["secret"], "input": encoded["input"],
            "caller": {"kind": "owner", "personId": OPERATION},
        }),
        json!({
            "sessionId": encoded["sessionId"], "secret": encoded["secret"],
            "input": {"kind": "list", "caller": {"kind": "owner", "personId": OPERATION}},
        }),
    ] {
        assert!(serde_json::from_value::<SessionCommand>(invalid).is_err());
    }
}
