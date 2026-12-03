//! The wake RPCs refuse, at the link boundary, any reply that does not answer the request
//! that was sent: another request's echo, an answer of another kind or for other identities,
//! a list page outside its filters, another page or one beyond its limit, another wait's
//! answer, or an error about another
//! operation.
use super::{
    CheckedWakeReply, FirstFireExpectation, WaitWakeFirstFireRpc, WakeCommandRpc,
    WakeReplyExpectation, WakeReplyMismatch,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedDispatchError, CorrelatedRpc, Envelope, dispatch_correlated};
use serde_json::{Value, json};
use std::future::Future;
use std::task::{Context, Poll, Waker};
use workspace_model::s4a_wake_wire::{
    FirstFireAnswer, FirstFireReply, FirstFireResult, NextActionMismatch, WaitFirstFireRequest,
    WakeCommand, WakeCommandReply, WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeNextAction,
    WakeOperationError, WakeResult,
};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a1";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER_OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const OTHER_WAKE: &str = "019f0000-0000-7000-8000-000000000004";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn organization() -> OrganizationId {
    serde_json::from_value(json!(ORGANIZATION)).unwrap()
}

fn caller() -> Value {
    json!({"kind": "session", "session": {"machineId": MACHINE, "sessionId": "provider/one"}})
}

fn command(operation: Value) -> WakeCommand {
    serde_json::from_value(json!({"caller": caller(), "operation": operation})).unwrap()
}

fn cancel(operation_id: &str, wake_id: &str) -> Value {
    json!({"kind": "cancel", "operationId": operation_id, "wakeId": wake_id})
}

fn cancelled_reply(request: &WakeCommand, operation_id: &str, wake_id: &str) -> WakeCommandReply {
    serde_json::from_value(json!({
        "subject": request.operation.subject(),
        "result": {"kind": "answered", "value": {
            "kind": "cancelled", "operationId": operation_id, "wakeId": wake_id,
            "deliveryOutcome": "handoffInFlight",
        }},
    }))
    .unwrap()
}

/// Drives a correlated dispatch whose route answers immediately.
fn dispatch_wake(
    request: WakeCommand,
    reply: WakeCommandReply,
) -> Result<Envelope<OrganizationId, WakeCommandReply>, CorrelatedDispatchError<WakeReplyMismatch>>
{
    let envelope = Envelope {
        target: organization(),
        body: request,
    };
    let expected_target = organization();
    ready(dispatch_correlated::<WakeCommandRpc, _, _>(
        &expected_target,
        envelope,
        |_| async { reply },
    ))
}

/// These futures perform no I/O and are ready at first poll.
fn ready<Output>(future: impl Future<Output = Output>) -> Output {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the route answers at first poll"),
    }
}

#[test]
fn a_matching_wake_reply_crosses_the_link_and_mismatches_are_refused() {
    let request = command(cancel(OPERATION, WAKE));
    let own = cancelled_reply(&request, OPERATION, WAKE);
    let delivered = dispatch_wake(request.clone(), own.clone()).unwrap();
    assert_eq!(delivered.target, organization());
    assert_eq!(delivered.body, own);

    let other_request = command(cancel(OTHER_OPERATION, WAKE));
    let echoes_other = cancelled_reply(&other_request, OTHER_OPERATION, WAKE);
    assert_eq!(
        dispatch_wake(request.clone(), echoes_other),
        Err(CorrelatedDispatchError::InvalidReply(
            WakeReplyMismatch::OtherRequest
        ))
    );
    for (operation_id, wake_id) in [(OTHER_OPERATION, WAKE), (OPERATION, OTHER_WAKE)] {
        assert_eq!(
            dispatch_wake(
                request.clone(),
                cancelled_reply(&request, operation_id, wake_id)
            ),
            Err(CorrelatedDispatchError::InvalidReply(
                WakeReplyMismatch::AnswerDoesNotFit
            ))
        );
    }
    let mut wrong_kind = own.clone();
    wrong_kind.result = serde_json::from_value(json!({"kind": "answered", "value": {
        "kind": "paused", "operationId": OPERATION, "wakeId": WAKE,
    }}))
    .unwrap();
    assert_eq!(
        WakeCommandRpc::check_reply(WakeReplyExpectation::from_command(&request), wrong_kind),
        Err(WakeReplyMismatch::AnswerDoesNotFit)
    );

    let mut error = WakeOperationError::about(
        &request.operation,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetrySameOperation,
    )
    .unwrap();
    let mut failed = own;
    failed.result = WakeResult::Failed(error.clone());
    let checked: CheckedWakeReply =
        WakeCommandRpc::check_reply(WakeReplyExpectation::from_command(&request), failed.clone())
            .unwrap();
    assert_eq!(checked.result(), &WakeResult::Failed(error.clone()));
    error.operation_id = Some(serde_json::from_value(json!(OTHER_OPERATION)).unwrap());
    failed.result = WakeResult::Failed(error);
    assert_eq!(
        WakeCommandRpc::check_reply(WakeReplyExpectation::from_command(&request), failed),
        Err(WakeReplyMismatch::ErrorConcernsOtherRequest)
    );
}

#[test]
fn a_finished_reply_is_taken_only_for_the_lifecycle_command_it_names() {
    // Arrange: Central answered the cancel by finishing the wake on its time limit.
    let request = command(cancel(OPERATION, WAKE));
    let finished = |requested: &str| -> WakeCommandReply {
        serde_json::from_value(json!({
            "subject": request.operation.subject(),
            "result": {"kind": "answered", "value": {
                "kind": "finished", "operationId": OPERATION, "requested": requested,
                "wakeId": WAKE, "reason": "timeLimit",
                "latestChangeId": "019f0000-0000-7000-8000-0000000000c1",
                "deliveryOutcome": "noDelivery",
            }},
        }))
        .unwrap()
    };

    // Act
    let own = WakeCommandRpc::check_reply(
        WakeReplyExpectation::from_command(&request),
        finished("cancel"),
    );
    let pause = WakeCommandRpc::check_reply(
        WakeReplyExpectation::from_command(&request),
        finished("pause"),
    );

    // Assert
    assert_eq!(own.map(CheckedWakeReply::into_wire), Ok(finished("cancel")));
    assert_eq!(pause, Err(WakeReplyMismatch::AnswerDoesNotFit));
}

#[test]
fn a_read_reply_must_answer_the_read_that_was_sent() {
    let request = command(json!({"kind": "list", "limit": 5}));
    let listed: WakeCommandReply = serde_json::from_value(json!({
        "subject": request.operation.subject(),
        "result": {"kind": "answered", "value": {
            "kind": "listed", "limit": 5, "afterWakeId": null, "wakes": [],
            "nextAfterWakeId": null,
        }},
    }))
    .unwrap();
    let checked =
        WakeCommandRpc::check_reply(WakeReplyExpectation::from_command(&request), listed.clone())
            .unwrap();
    assert_eq!(WakeCommandRpc::into_wire(checked), listed);

    let show = command(json!({"kind": "show", "wakeId": WAKE}));
    let mut listed_for_show = listed;
    listed_for_show.subject = show.operation.subject();
    assert_eq!(
        WakeCommandRpc::check_reply(WakeReplyExpectation::from_command(&show), listed_for_show),
        Err(WakeReplyMismatch::AnswerDoesNotFit)
    );
}

fn session(name: &str) -> Value {
    json!({"machineId": MACHINE, "sessionId": name})
}

/// A listed wake, without its text, targeting `target`.
fn listed_wake(wake_id: &str, target: &str) -> Value {
    json!({
        "wakeId": wake_id,
        "creator": caller(),
        "target": session(target),
        "deliveryMode": "auto",
        "generationGuard": null,
        "timing": {"kind": "interval", "seconds": 900},
        "createdAt": "2030-01-01T00:00:00Z",
        "expiresAt": "2030-01-02T00:00:00Z",
        "state": {"state": "active"},
        "nextDueAt": null,
        "firstFire": null,
        "latestDelivery": null,
        "latestChangeId": "019f0000-0000-7000-8000-0000000000c1",
    })
}

/// A reply to `request` carrying a listed page with the page fields it echoes.
fn listed_reply(
    request: &WakeCommand,
    limit: u16,
    after_wake_id: Option<&str>,
    wakes: Vec<Value>,
) -> WakeCommandReply {
    serde_json::from_value(json!({
        "subject": request.operation.subject(),
        "result": {"kind": "answered", "value": {
            "kind": "listed", "limit": limit, "afterWakeId": after_wake_id, "wakes": wakes,
            "nextAfterWakeId": null,
        }},
    }))
    .unwrap()
}

#[test]
fn a_list_page_for_another_page_or_beyond_its_limit_never_crosses_the_link() {
    // Arrange: a continuation after WAKE, one wake per page.
    let request = command(json!({"kind": "list", "limit": 1, "afterWakeId": WAKE}));
    let third = "019f0000-0000-7000-8000-000000000007";
    let refused = Err(CorrelatedDispatchError::InvalidReply(
        WakeReplyMismatch::AnswerDoesNotFit,
    ));

    // Act and assert: only the continuation itself, within its limit, crosses.
    let own = listed_reply(
        &request,
        1,
        Some(WAKE),
        vec![listed_wake(OTHER_WAKE, "provider/a")],
    );
    assert_eq!(
        dispatch_wake(request.clone(), own.clone()).unwrap().body,
        own
    );
    let first_page = listed_reply(&request, 1, None, vec![listed_wake(WAKE, "provider/a")]);
    assert_eq!(dispatch_wake(request.clone(), first_page), refused);
    let oversized = listed_reply(
        &request,
        1,
        Some(WAKE),
        vec![
            listed_wake(OTHER_WAKE, "provider/a"),
            listed_wake(third, "provider/a"),
        ],
    );
    assert_eq!(dispatch_wake(request, oversized), refused);
}

#[test]
fn a_list_page_whose_continuation_loops_or_rewinds_never_crosses_the_link() {
    // Arrange: a continuation after WAKE, two wakes per page.
    let request = command(json!({"kind": "list", "limit": 2, "afterWakeId": WAKE}));
    let third = "019f0000-0000-7000-8000-000000000007";
    let page = |wakes: Vec<Value>, next: Option<&str>| {
        let mut reply = listed_reply(&request, 2, Some(WAKE), wakes);
        let WakeResult::Answered(listed) = &mut reply.result else {
            panic!("a listed page is an answer");
        };
        let mut wire = serde_json::to_value(&*listed).unwrap();
        wire["nextAfterWakeId"] = json!(next);
        *listed = serde_json::from_value(wire).unwrap();
        reply
    };
    let refused = Err(CorrelatedDispatchError::InvalidReply(
        WakeReplyMismatch::AnswerDoesNotFit,
    ));

    // Act and assert: a continuation that repeats or rewinds the page is refused at the link.
    let ahead = page(
        vec![
            listed_wake(OTHER_WAKE, "provider/a"),
            listed_wake(third, "provider/a"),
        ],
        Some(third),
    );
    assert_eq!(
        dispatch_wake(request.clone(), ahead.clone()).unwrap().body,
        ahead
    );
    let looped = page(vec![listed_wake(OTHER_WAKE, "provider/a")], Some(WAKE));
    assert_eq!(dispatch_wake(request.clone(), looped), refused);
    let empty_loop = page(vec![], Some(WAKE));
    assert_eq!(dispatch_wake(request.clone(), empty_loop), refused);
    let rewound = page(
        vec![
            listed_wake(OTHER_WAKE, "provider/a"),
            listed_wake(third, "provider/a"),
        ],
        Some(OTHER_WAKE),
    );
    assert_eq!(dispatch_wake(request, rewound), refused);
}

#[test]
fn a_list_page_for_another_session_never_crosses_the_link() {
    // Arrange: a list filtered to session A, answered with session B's wake.
    let request = command(json!({"kind": "list", "target": session("provider/a")}));
    let page = |target: &str| listed_reply(&request, 50, None, vec![listed_wake(WAKE, target)]);

    // Act and assert
    assert!(dispatch_wake(request.clone(), page("provider/a")).is_ok());
    assert_eq!(
        dispatch_wake(request.clone(), page("provider/b")),
        Err(CorrelatedDispatchError::InvalidReply(
            WakeReplyMismatch::AnswerDoesNotFit
        ))
    );
}

#[test]
fn wake_frames_validate_against_their_published_schemas() {
    let request = command(cancel(OPERATION, WAKE));
    let reply = cancelled_reply(&request, OPERATION, WAKE);
    let request_schema = serde_json::to_value(schemars::schema_for!(
        Envelope<OrganizationId, WakeCommand>
    ))
    .unwrap();
    let reply_schema = serde_json::to_value(schemars::schema_for!(
        Envelope<OrganizationId, WakeCommandReply>
    ))
    .unwrap();
    let request_wire = serde_json::to_value(Envelope {
        target: organization(),
        body: request,
    })
    .unwrap();
    let reply_wire = serde_json::to_value(Envelope {
        target: organization(),
        body: reply,
    })
    .unwrap();
    let request_validator = jsonschema::validator_for(&request_schema).unwrap();
    let reply_validator = jsonschema::validator_for(&reply_schema).unwrap();
    assert!(request_validator.is_valid(&request_wire));
    assert!(reply_validator.is_valid(&reply_wire));

    let mut marked = request_wire;
    marked["body"]["operation"]["markDelivered"] = json!(true);
    assert!(!request_validator.is_valid(&marked));
    assert!(serde_json::from_value::<Envelope<OrganizationId, WakeCommand>>(marked).is_err());
}

#[test]
fn a_first_fire_reply_must_answer_the_wait_that_was_sent() {
    let wait: WaitFirstFireRequest = serde_json::from_value(json!({
        "caller": caller(), "waitId": OPERATION, "wakeId": WAKE, "timeoutSeconds": 1500,
        "afterCursor": "after-1",
    }))
    .unwrap();
    let context = || WaitWakeFirstFireRpc::reply_context(&wait);
    let fired: FirstFireReply = serde_json::from_value(json!({
        "waitId": OPERATION,
        "wakeId": WAKE,
        "afterCursor": "after-1",
        "result": {"kind": "answered", "value": {
            "kind": "fired",
            "occurrenceId": OTHER_OPERATION,
            "dueAt": "2030-01-01T00:05:00Z",
            "firedAt": "2030-01-01T00:05:01Z",
        }},
    }))
    .unwrap();
    let checked = context().check(fired.clone()).unwrap();
    assert!(matches!(
        checked.result(),
        FirstFireResult::Answered(FirstFireAnswer::Fired { .. })
    ));
    assert_eq!(WaitWakeFirstFireRpc::into_wire(checked), fired);

    let mut other_wake = fired.clone();
    other_wake.wake_id = serde_json::from_value(json!(OTHER_WAKE)).unwrap();
    assert_eq!(
        context().check(other_wake),
        Err(WakeReplyMismatch::OtherRequest)
    );
    // Another wait on the same wake: its own wait id, or the cursor it continued from.
    let mut other_wait = fired.clone();
    other_wait.wait_id = serde_json::from_value(json!(OTHER_OPERATION)).unwrap();
    assert_eq!(
        context().check(other_wait),
        Err(WakeReplyMismatch::OtherRequest)
    );
    for cursor in [json!("after-2"), json!(null)] {
        let mut other_cursor = fired.clone();
        other_cursor.after_cursor = serde_json::from_value(cursor).unwrap();
        assert_eq!(
            context().check(other_cursor),
            Err(WakeReplyMismatch::OtherRequest)
        );
    }

    let wake_id = wait.wake_id.clone();
    let mut error = WakeOperationError::about_wait(
        &wake_id,
        WakeErrorCode::WaitLimitReached,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetryRequest,
    )
    .unwrap();
    // A wait records no operation id, so it is never told to resend one.
    assert_eq!(
        WakeOperationError::about_wait(
            &wake_id,
            WakeErrorCode::WaitLimitReached,
            WakeErrorStage::Link,
            WakeErrorClass::BrieflyUnavailable {},
            WakeNextAction::RetrySameOperation,
        ),
        Err(NextActionMismatch::NoOperationToRetry)
    );
    let mut failed = fired;
    failed.result = FirstFireResult::Failed(error.clone());
    assert!(context().check(failed.clone()).is_ok());
    let mut unnamed = error.clone();
    unnamed.wake_id = None;
    let mut unnamed_reply = failed.clone();
    unnamed_reply.result = FirstFireResult::Failed(unnamed);
    assert_eq!(
        context().check(unnamed_reply),
        Err(WakeReplyMismatch::ErrorConcernsOtherRequest),
        "an error that omits the waited-on wake is refused"
    );
    error.wake_id = Some(serde_json::from_value(json!(OTHER_WAKE)).unwrap());
    failed.result = FirstFireResult::Failed(error);
    assert_eq!(
        FirstFireExpectation::check(context(), failed),
        Err(WakeReplyMismatch::ErrorConcernsOtherRequest)
    );
}

#[test]
fn a_command_error_that_omits_the_wake_it_was_asked_about_is_refused() {
    let request = command(cancel(OPERATION, WAKE));
    let mut error = WakeOperationError::about(
        &request.operation,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetrySameOperation,
    )
    .unwrap();
    error.wake_id = None;
    let reply = WakeCommandReply {
        subject: request.operation.subject(),
        result: WakeResult::Failed(error),
    };
    assert_eq!(
        WakeCommandRpc::check_reply(WakeReplyExpectation::from_command(&request), reply),
        Err(WakeReplyMismatch::ErrorConcernsOtherRequest)
    );
}

#[test]
fn an_empty_page_never_leads_back_to_an_earlier_cursor_across_the_link() {
    // Arrange: an empty continuation after OTHER_WAKE; WAKE sorts below it, a third above.
    let request = command(json!({"kind": "list", "limit": 2, "afterWakeId": OTHER_WAKE}));
    let third = "019f0000-0000-7000-8000-000000000007";
    let empty_to = |next: &str| {
        let mut reply = listed_reply(&request, 2, Some(OTHER_WAKE), vec![]);
        let WakeResult::Answered(listed) = &mut reply.result else {
            panic!("a listed page is an answer");
        };
        let mut wire = serde_json::to_value(&*listed).unwrap();
        wire["nextAfterWakeId"] = json!(next);
        *listed = serde_json::from_value(wire).unwrap();
        reply
    };

    // Act and assert: an empty page may lead on, never back (after WAKE led here).
    assert!(dispatch_wake(request.clone(), empty_to(third)).is_ok());
    assert_eq!(
        dispatch_wake(request.clone(), empty_to(WAKE)),
        Err(CorrelatedDispatchError::InvalidReply(
            WakeReplyMismatch::AnswerDoesNotFit
        ))
    );
}

/// A reply failing `request` with a passing outage whose next step is `next_action`.
fn unavailable_reply(request: &WakeCommand, next_action: WakeNextAction) -> WakeCommandReply {
    let allowed_step = if request.operation.is_write() {
        WakeNextAction::RetrySameOperation
    } else {
        WakeNextAction::RetryRequest
    };
    let mut error = WakeOperationError::about(
        &request.operation,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        allowed_step,
    )
    .unwrap();
    error.next_action = next_action;
    WakeCommandReply {
        subject: request.operation.subject(),
        result: WakeResult::Failed(error),
    }
}

#[test]
fn an_error_crosses_the_link_only_with_the_resend_its_request_can_take() {
    // Arrange: an operation lookup is a read that names the id it looks up; a cancel is a write.
    let lookup = command(json!({"kind": "operationShow", "operationId": OPERATION}));
    let write = command(cancel(OPERATION, WAKE));
    let check = |request: &WakeCommand, next_action| {
        WakeCommandRpc::check_reply(
            WakeReplyExpectation::from_command(request),
            unavailable_reply(request, next_action),
        )
        .map(|checked| checked.into_wire())
    };
    let refused = Err(WakeReplyMismatch::ErrorConcernsOtherRequest);

    // Act and assert: the lookup is sent again as it is, still naming what it looked up; the
    // write only with its own operation id.
    let retried = check(&lookup, WakeNextAction::RetryRequest).unwrap();
    let WakeResult::Failed(error) = &retried.result else {
        panic!("the reply is a failure");
    };
    assert_eq!(
        error.operation_id.as_ref().map(|id| id.as_str()),
        Some(OPERATION)
    );
    assert_eq!(check(&lookup, WakeNextAction::RetrySameOperation), refused);
    assert_eq!(check(&write, WakeNextAction::RetryRequest), refused);
    assert!(check(&write, WakeNextAction::RetrySameOperation).is_ok());
}
