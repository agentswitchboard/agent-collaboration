//! The wake command RPC refuses, at the link boundary, any reply that does not answer the
//! request that was sent: another request's echo, an answer of another kind or for other
//! identities, a list page outside its filters, another page or one beyond its limit, or an
//! error about another operation.
use super::{
    CheckedWakeReply, WakeCommandRpc, WakeReplyExpectation, WakeReplyMismatch, WakeSessionCall,
};
use fleet_identity_protocol::{OrganizationId, SessionSecret};
use fleet_rpc::{CorrelatedDispatchError, CorrelatedRpc, Envelope, dispatch_correlated};
use serde_json::{Value, json};
use std::future::Future;
use std::task::{Context, Poll, Waker};
use workspace_model::s4a_wake_wire::{
    WakeCommandReply, WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeNextAction, WakeOperation,
    WakeOperationError, WakeResult,
};

pub(super) const ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a1";
pub(super) const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
pub(super) const OTHER_OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
pub(super) const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
pub(super) const OTHER_WAKE: &str = "019f0000-0000-7000-8000-000000000004";
pub(super) const SESSION: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

/// A wake command as one of the Mac's sessions sends it.
pub(super) type WakeCall = WakeSessionCall<SessionSecret, WakeOperation>;

pub(super) fn organization() -> OrganizationId {
    serde_json::from_value(json!(ORGANIZATION)).unwrap()
}

pub(super) fn secret() -> SessionSecret {
    SessionSecret::from_bytes(&[7; 32])
}

fn caller() -> Value {
    json!({"kind": "session", "session": {"machineId": MACHINE, "sessionId": "provider/one"}})
}

pub(super) fn command(operation: Value) -> WakeCall {
    WakeSessionCall {
        session_id: SESSION.parse().unwrap(),
        secret: secret(),
        input: serde_json::from_value(operation).unwrap(),
    }
}

pub(super) fn cancel(operation_id: &str, wake_id: &str) -> Value {
    json!({"kind": "cancel", "operationId": operation_id, "wakeId": wake_id})
}

pub(super) fn cancelled_reply(
    request: &WakeCall,
    operation_id: &str,
    wake_id: &str,
) -> WakeCommandReply {
    serde_json::from_value(json!({
        "subject": request.input.subject(),
        "result": {"kind": "answered", "value": {
            "kind": "cancelled", "operationId": operation_id, "wakeId": wake_id,
            "deliveryOutcome": "handoffInFlight",
        }},
    }))
    .unwrap()
}

fn expect(request: &WakeCall) -> WakeReplyExpectation {
    WakeReplyExpectation::from_operation(&request.input)
}

/// Drives a correlated dispatch whose route answers immediately.
fn dispatch_wake(
    request: WakeCall,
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
        WakeCommandRpc::check_reply(expect(&request), wrong_kind),
        Err(WakeReplyMismatch::AnswerDoesNotFit)
    );

    let mut error = WakeOperationError::about(
        &request.input,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetrySameOperation,
    )
    .unwrap();
    let mut failed = own;
    failed.result = WakeResult::Failed(error.clone());
    let checked: CheckedWakeReply =
        WakeCommandRpc::check_reply(expect(&request), failed.clone()).unwrap();
    assert_eq!(checked.result(), &WakeResult::Failed(error.clone()));
    error.operation_id = Some(serde_json::from_value(json!(OTHER_OPERATION)).unwrap());
    failed.result = WakeResult::Failed(error);
    assert_eq!(
        WakeCommandRpc::check_reply(expect(&request), failed),
        Err(WakeReplyMismatch::ErrorConcernsOtherRequest)
    );
}

#[test]
fn a_finished_reply_is_taken_only_for_the_lifecycle_command_it_names() {
    // Arrange: Central answered the cancel by finishing the wake on its time limit.
    let request = command(cancel(OPERATION, WAKE));
    let finished = |requested: &str| -> WakeCommandReply {
        serde_json::from_value(json!({
            "subject": request.input.subject(),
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
    let own = WakeCommandRpc::check_reply(expect(&request), finished("cancel"));
    let pause = WakeCommandRpc::check_reply(expect(&request), finished("pause"));

    // Assert
    assert_eq!(own.map(CheckedWakeReply::into_wire), Ok(finished("cancel")));
    assert_eq!(pause, Err(WakeReplyMismatch::AnswerDoesNotFit));
}

#[test]
fn a_read_reply_must_answer_the_read_that_was_sent() {
    let request = command(json!({"kind": "list", "limit": 5}));
    let listed: WakeCommandReply = serde_json::from_value(json!({
        "subject": request.input.subject(),
        "result": {"kind": "answered", "value": {
            "kind": "listed", "limit": 5, "afterWakeId": null, "wakes": [],
            "nextAfterWakeId": null,
        }},
    }))
    .unwrap();
    let checked = WakeCommandRpc::check_reply(expect(&request), listed.clone()).unwrap();
    assert_eq!(WakeCommandRpc::into_wire(checked), listed);

    let show = command(json!({"kind": "show", "wakeId": WAKE}));
    let mut listed_for_show = listed;
    listed_for_show.subject = show.input.subject();
    assert_eq!(
        WakeCommandRpc::check_reply(expect(&show), listed_for_show),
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
    request: &WakeCall,
    limit: u16,
    after_wake_id: Option<&str>,
    wakes: Vec<Value>,
) -> WakeCommandReply {
    serde_json::from_value(json!({
        "subject": request.input.subject(),
        "result": {"kind": "answered", "value": {
            "kind": "listed", "limit": limit, "afterWakeId": after_wake_id, "wakes": wakes,
            "nextAfterWakeId": null,
        }},
    }))
    .unwrap()
}

/// `reply`'s listed page with its continuation replaced by `next`.
fn continued_to(mut reply: WakeCommandReply, next: Option<&str>) -> WakeCommandReply {
    let WakeResult::Answered(listed) = &mut reply.result else {
        panic!("a listed page is an answer");
    };
    let mut wire = serde_json::to_value(&*listed).unwrap();
    wire["nextAfterWakeId"] = json!(next);
    *listed = serde_json::from_value(wire).unwrap();
    reply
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
        continued_to(listed_reply(&request, 2, Some(WAKE), wakes), next)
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
fn a_command_error_that_omits_the_wake_it_was_asked_about_is_refused() {
    let request = command(cancel(OPERATION, WAKE));
    let mut error = WakeOperationError::about(
        &request.input,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetrySameOperation,
    )
    .unwrap();
    error.wake_id = None;
    let reply = WakeCommandReply {
        subject: request.input.subject(),
        result: WakeResult::Failed(error),
    };
    assert_eq!(
        WakeCommandRpc::check_reply(expect(&request), reply),
        Err(WakeReplyMismatch::ErrorConcernsOtherRequest)
    );
}

#[test]
fn an_empty_page_never_leads_back_to_an_earlier_cursor_across_the_link() {
    // Arrange: an empty continuation after OTHER_WAKE; WAKE sorts below it, a third above.
    let request = command(json!({"kind": "list", "limit": 2, "afterWakeId": OTHER_WAKE}));
    let third = "019f0000-0000-7000-8000-000000000007";
    let empty_to = |next: &str| {
        continued_to(
            listed_reply(&request, 2, Some(OTHER_WAKE), vec![]),
            Some(next),
        )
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
fn unavailable_reply(request: &WakeCall, next_action: WakeNextAction) -> WakeCommandReply {
    let allowed_step = if request.input.is_write() {
        WakeNextAction::RetrySameOperation
    } else {
        WakeNextAction::RetryRequest
    };
    let mut error = WakeOperationError::about(
        &request.input,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        allowed_step,
    )
    .unwrap();
    error.next_action = next_action;
    WakeCommandReply {
        subject: request.input.subject(),
        result: WakeResult::Failed(error),
    }
}

#[test]
fn an_error_crosses_the_link_only_with_the_resend_its_request_can_take() {
    // Arrange: an operation lookup is a read that names the id it looks up; a cancel is a write.
    let lookup = command(json!({"kind": "operationShow", "operationId": OPERATION}));
    let write = command(cancel(OPERATION, WAKE));
    let check = |request: &WakeCall, next_action| {
        WakeCommandRpc::check_reply(expect(request), unavailable_reply(request, next_action))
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
