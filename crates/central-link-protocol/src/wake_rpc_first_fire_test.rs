//! The first-fire wait RPC refuses, at the link boundary, a reply for another wait (its wake,
//! its wait id or the cursor it continued from) and an error about anything but the wake
//! waited on.
use super::tests::{OPERATION, OTHER_OPERATION, OTHER_WAKE, SESSION, WAKE, secret};
use super::{
    FirstFireExpectation, WaitFirstFireSessionInput, WaitWakeFirstFireRpc, WakeReplyMismatch,
    WakeSessionCall,
};
use fleet_identity_protocol::SessionSecret;
use fleet_rpc::CorrelatedRpc;
use serde_json::{Value, json};
use workspace_model::s4a_wake_wire::{
    FirstFireAnswer, FirstFireReply, FirstFireResult, NextActionMismatch, WakeErrorClass,
    WakeErrorCode, WakeErrorStage, WakeNextAction, WakeOperationError,
};

/// A first-fire wait as one of the Mac's sessions sends it.
pub(super) fn wait(input: Value) -> WakeSessionCall<SessionSecret, WaitFirstFireSessionInput> {
    WakeSessionCall {
        session_id: SESSION.parse().unwrap(),
        secret: secret(),
        input: serde_json::from_value(input).unwrap(),
    }
}

#[test]
fn a_first_fire_reply_must_answer_the_wait_that_was_sent() {
    let wait = wait(json!({
        "waitId": OPERATION, "wakeId": WAKE, "timeoutSeconds": 1500, "afterCursor": "after-1",
    }));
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

    let wake_id = wait.input.wake_id.clone();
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
fn a_wait_names_its_wait_and_wake_and_defaults_its_timeout_and_cursor() {
    // Arrange
    let minimal = json!({"waitId": OPERATION, "wakeId": WAKE});

    // Act
    let decoded: WaitFirstFireSessionInput = serde_json::from_value(minimal).unwrap();

    // Assert: sixty seconds, from the start of the wait.
    assert_eq!(decoded.timeout_seconds.get(), 60);
    assert_eq!(decoded.after_cursor, None);
    for refused in [
        json!({"wakeId": WAKE}),
        json!({"waitId": OPERATION}),
        json!({"waitId": OPERATION, "wakeId": WAKE, "timeoutSeconds": 0}),
        json!({"waitId": OPERATION, "wakeId": WAKE, "timeoutSeconds": 1501}),
        json!({"waitId": OPERATION, "wakeId": WAKE, "afterCursor": "not a cursor"}),
        json!({"waitId": OPERATION, "wakeId": WAKE, "caller": {"kind": "owner"}}),
        json!([OPERATION, WAKE, 60, null]),
    ] {
        assert!(
            serde_json::from_value::<WaitFirstFireSessionInput>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}
