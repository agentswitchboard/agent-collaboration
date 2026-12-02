//! Which resend a wake error may offer is the request's to say. A write is sent again only
//! with its own operation id; a read, a first-fire wait and an operation lookup are sent again
//! as they are, and a read is never sent to look up an operation. An operation lookup names the
//! id it looks up, so an error alone cannot tell it from a write: the error that answers a
//! request, built or received, is checked against that request's kind.
use super::consistency_tests::error_wire;
use super::{
    NextActionMismatch, WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeNextAction,
    WakeOperation, WakeOperationError, WakeOperationStatus,
};
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn operation(wire: Value) -> WakeOperation {
    serde_json::from_value(wire).unwrap()
}

fn lookup() -> WakeOperation {
    operation(json!({"kind": "operationShow", "operationId": OPERATION}))
}

fn cancel() -> WakeOperation {
    operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}))
}

fn send() -> WakeOperation {
    operation(json!({
        "kind": "send", "operationId": OPERATION,
        "target": {"machineId": MACHINE, "sessionId": "provider/session-1"},
        "timing": {"kind": "after", "seconds": 600}, "expiry": {"kind": "none"},
        "text": "check the build", "deliveryMode": "auto", "onExisting": "refuse",
    }))
}

/// The error for `about`, of `class`, saying `action`.
fn build(
    about: &WakeOperation,
    class: WakeErrorClass,
    action: WakeNextAction,
) -> Result<WakeOperationError, NextActionMismatch> {
    WakeOperationError::about(
        about,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        class,
        action,
    )
}

/// A received error of `class` naming `operation_id` and saying `action`.
fn received(class: Value, what_changed: &str, operation_id: Value, action: &str) -> Value {
    let mut wire = error_wire(class, what_changed, action);
    wire["operationId"] = operation_id;
    wire
}

fn decode(wire: Value) -> Result<WakeOperationError, serde_json::Error> {
    serde_json::from_value(wire)
}

#[test]
fn a_failed_operation_lookup_is_sent_again_as_it_is_and_still_names_what_it_looked_up() {
    // Arrange
    let subject = lookup().subject();

    // Act
    let retried = build(
        &lookup(),
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetryRequest,
    )
    .unwrap();
    let wire = serde_json::to_value(&retried).unwrap();

    // Assert: it names the id looked up, reads back whole and answers the lookup.
    assert_eq!(
        retried.operation_id.as_ref().map(|id| id.as_str()),
        Some(OPERATION)
    );
    assert_eq!(decode(wire).unwrap(), retried);
    assert!(retried.concerns(&subject));
}

#[test]
fn a_failed_operation_lookup_is_never_retried_or_looked_up_as_an_operation() {
    // Arrange: the lookup is a read, though it names the id it looks up.
    let subject = lookup().subject();
    let unavailable = || WakeErrorClass::BrieflyUnavailable {};

    // Act
    let same_operation = build(&lookup(), unavailable(), WakeNextAction::RetrySameOperation);
    let show_uncertain = build(
        &lookup(),
        WakeErrorClass::Uncertain {},
        WakeNextAction::ShowOperation,
    );
    let show_conflict = build(
        &lookup(),
        WakeErrorClass::OperationConflict {},
        WakeNextAction::ShowOperation,
    );

    // Assert: neither can be built, and a received one is not taken for the lookup.
    assert_eq!(
        same_operation,
        Err(NextActionMismatch::ReadCannotRetryOperation)
    );
    assert_eq!(
        show_uncertain,
        Err(NextActionMismatch::ReadCannotShowOperation)
    );
    assert_eq!(
        show_conflict,
        Err(NextActionMismatch::ReadCannotShowOperation)
    );
    for wire in [
        received(
            json!({"kind": "brieflyUnavailable"}),
            "nothing",
            json!(OPERATION),
            "retrySameOperation",
        ),
        received(
            json!({"kind": "uncertain"}),
            "unknown",
            json!(OPERATION),
            "showOperation",
        ),
    ] {
        let error = decode(wire.clone()).unwrap();
        assert!(!error.concerns(&subject), "{wire}");
    }
}

#[test]
fn a_write_is_never_sent_again_without_its_operation_id() {
    for write in [send(), cancel()] {
        // Arrange
        let subject = write.subject();
        let plain = received(
            json!({"kind": "brieflyUnavailable"}),
            "nothing",
            json!(OPERATION),
            "retryRequest",
        );
        let same = received(
            json!({"kind": "brieflyUnavailable"}),
            "nothing",
            json!(OPERATION),
            "retrySameOperation",
        );

        // Act
        let built = build(
            &write,
            WakeErrorClass::BrieflyUnavailable {},
            WakeNextAction::RetryRequest,
        );

        // Assert: refused when built and when received; resending with its id is taken.
        assert_eq!(built, Err(NextActionMismatch::WriteNeedsItsOperationId));
        assert!(!decode(plain).unwrap().concerns(&subject), "{subject:?}");
        assert!(decode(same).unwrap().concerns(&subject), "{subject:?}");
    }
}

#[test]
fn a_recorded_failure_is_a_writes_and_never_says_to_send_it_again_without_its_id() {
    // Arrange: an operation lookup reports the failure Central recorded for the write.
    let queried = OPERATION.to_owned().try_into().unwrap();
    let recorded = |action: &str| {
        let wire = received(
            json!({"kind": "brieflyUnavailable"}),
            "nothing",
            json!(OPERATION),
            action,
        );
        serde_json::from_value::<WakeOperationStatus>(json!({"status": "failed", "error": wire}))
            .unwrap()
    };

    // Act and assert
    assert!(recorded("retrySameOperation").concerns(&queried));
    assert!(!recorded("retryRequest").concerns(&queried));
}

#[test]
fn a_read_or_wait_is_sent_again_as_it_is_and_never_with_an_operation_id() {
    // Arrange: a list, a show and a first-fire wait carry no operation id.
    let wake_id: workspace_ids::WakeId = serde_json::from_value(json!(WAKE)).unwrap();
    let reads = [
        operation(json!({"kind": "list"})),
        operation(json!({"kind": "show", "wakeId": WAKE})),
    ];
    let build_wait = |action| {
        WakeOperationError::about_wait(
            &wake_id,
            WakeErrorCode::WaitLimitReached,
            WakeErrorStage::Link,
            WakeErrorClass::BrieflyUnavailable {},
            action,
        )
    };
    let unavailable = || WakeErrorClass::BrieflyUnavailable {};

    // Act and assert: each is sent again as it is; none resends an operation id.
    for read in &reads {
        assert_eq!(
            build(read, unavailable(), WakeNextAction::RetrySameOperation),
            Err(NextActionMismatch::NoOperationToRetry)
        );
        let retried = build(read, unavailable(), WakeNextAction::RetryRequest).unwrap();
        assert!(retried.concerns(&read.subject()));
    }
    assert_eq!(
        build_wait(WakeNextAction::RetrySameOperation),
        Err(NextActionMismatch::NoOperationToRetry)
    );
    assert!(build_wait(WakeNextAction::RetryRequest).is_ok());
    let brief = json!({"kind": "brieflyUnavailable"});
    let unnamed_retry = decode(received(
        brief.clone(),
        "nothing",
        Value::Null,
        "retrySameOperation",
    ));
    assert!(
        unnamed_retry.as_ref().is_err_and(|error| error
            .to_string()
            .contains("resends an operation id the error does not name")),
        "{unnamed_retry:?}"
    );
    let mut absent = received(brief.clone(), "nothing", Value::Null, "retrySameOperation");
    absent.as_object_mut().unwrap().remove("operationId");
    assert!(decode(absent).is_err());
    assert!(decode(received(brief, "nothing", Value::Null, "retryRequest")).is_ok());
}
