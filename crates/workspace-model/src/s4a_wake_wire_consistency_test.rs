//! A decoded wake request, answer or error never holds a contradiction: no extra field on a
//! field-less expiry or a reconcile answer, no error that drops an identity its request
//! named, no error whose `whatChanged` or `nextAction` disagrees with its class or that says
//! to show an operation it does not name, no invalid
//! field outside the closed list, and no reconcile answer whose state is one its evidence
//! cannot leave (while a queued retry stays reportable).
use super::{
    DeliveryEvidence, NextActionMismatch, WakeAnswer, WakeChangeExtent, WakeDeliveryState,
    WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeNextAction, WakeOperation,
    WakeOperationError,
};
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const DELIVERY: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn send_with_expiry(expiry: Value) -> Value {
    json!({
        "kind": "send",
        "operationId": OPERATION,
        "target": {"machineId": MACHINE, "sessionId": "provider/session-1"},
        "timing": {"kind": "after", "seconds": 600},
        "expiry": expiry,
        "text": "check the build",
        "deliveryMode": "auto",
        "onExisting": "refuse",
    })
}

#[test]
fn a_field_less_expiry_with_any_field_is_refused_inside_a_send() {
    // Arrange
    let plain = send_with_expiry(json!({"kind": "none"}));
    let marked = send_with_expiry(json!({"kind": "none", "markDelivered": true}));

    // Act
    let accepted = serde_json::from_value::<WakeOperation>(plain);
    let refused = serde_json::from_value::<WakeOperation>(marked);

    // Assert
    assert!(accepted.is_ok());
    assert!(refused.is_err());
}

fn operation(wire: Value) -> WakeOperation {
    serde_json::from_value(wire).unwrap()
}

/// A passing outage: a write is resent with its operation id, a read is simply sent again.
fn unavailable(about: &WakeOperation) -> WakeOperationError {
    let retry = if about.is_write() {
        WakeNextAction::RetrySameOperation
    } else {
        WakeNextAction::RetryRequest
    };
    WakeOperationError::about(
        about,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        retry,
    )
    .unwrap()
}

#[test]
fn an_error_that_drops_the_wake_or_delivery_its_request_named_concerns_no_request() {
    // Arrange
    let cancel = operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}));
    let discard = operation(json!({
        "kind": "deliveryDiscard", "operationId": OPERATION, "deliveryId": DELIVERY,
    }));
    let mut without_wake = unavailable(&cancel);
    without_wake.wake_id = None;
    let mut without_delivery = unavailable(&discard);
    without_delivery.delivery_id = None;

    // Act and assert: `about` names every identity, and a reply that drops one is refused.
    assert!(unavailable(&cancel).concerns(&cancel.subject()));
    assert!(unavailable(&discard).concerns(&discard.subject()));
    assert!(!without_wake.concerns(&cancel.subject()));
    assert!(!without_delivery.concerns(&discard.subject()));
}

pub(super) fn error_wire(class: Value, what_changed: &str, next_action: &str) -> Value {
    json!({
        "code": "outcomeUnknown",
        "stage": "link",
        "class": class,
        "wakeId": WAKE,
        "deliveryId": null,
        "operationId": OPERATION,
        "whatChanged": what_changed,
        "nextAction": next_action,
    })
}

#[test]
fn an_error_whose_what_changed_contradicts_its_class_is_refused() {
    // Arrange: every class beside every extent, each with a next action its class allows.
    let classes = [
        (
            json!({"kind": "invalidRequest", "field": "timing.at"}),
            "fixRequest",
        ),
        (json!({"kind": "operationConflict"}), "refreshThenDecide"),
        (json!({"kind": "brieflyUnavailable"}), "retrySameOperation"),
        (json!({"kind": "partlyApplied"}), "showOperation"),
        (json!({"kind": "uncertain"}), "showOperation"),
    ];
    for (class, next_action) in classes {
        let expected: WakeErrorClass = serde_json::from_value(class.clone()).unwrap();
        for extent in [
            WakeChangeExtent::Nothing,
            WakeChangeExtent::SomeApplied,
            WakeChangeExtent::Unknown,
        ] {
            let word = serde_json::to_value(extent).unwrap();

            // Act
            let decoded = serde_json::from_value::<WakeOperationError>(error_wire(
                class.clone(),
                word.as_str().unwrap(),
                next_action,
            ));

            // Assert: only the extent the class states decodes.
            assert_eq!(
                decoded.is_ok(),
                expected.what_changed() == extent,
                "{class} with {word}"
            );
        }
    }
}

fn reconciled(evidence: Value, state: Value) -> Value {
    json!({
        "kind": "deliveryReconciled",
        "operationId": OPERATION,
        "deliveryId": DELIVERY,
        "evidence": evidence,
        "state": state,
    })
}

const ALL_STATES: [WakeDeliveryState; 6] = [
    WakeDeliveryState::Undispatched,
    WakeDeliveryState::Dispatching,
    WakeDeliveryState::Uncertain,
    WakeDeliveryState::Accepted,
    WakeDeliveryState::NotDelivered,
    WakeDeliveryState::DiscardedPossiblyDelivered,
];

#[test]
fn a_reconcile_answer_decodes_only_the_states_its_evidence_can_leave() {
    // Arrange: every evidence beside every state, and the four pairs R10 and R15 allow.
    let evidence = [
        json!({"kind": "acceptedBySession", "acceptedAt": "2030-01-01T00:05:00Z"}),
        json!({"kind": "notDelivered"}),
        json!({"kind": "noEvidence"}),
    ];
    let allowed = [
        ("acceptedBySession", WakeDeliveryState::Accepted),
        ("notDelivered", WakeDeliveryState::NotDelivered),
        ("notDelivered", WakeDeliveryState::Undispatched),
        ("noEvidence", WakeDeliveryState::Uncertain),
    ];
    let mut decoded_pairs = 0;

    for found in &evidence {
        for state in ALL_STATES {
            let wire = reconciled(found.clone(), serde_json::to_value(state).unwrap());

            // Act
            let decoded = serde_json::from_value::<WakeAnswer>(wire.clone());

            // Assert: exactly the allowed pairs decode, and they read back unchanged.
            let kind = found["kind"].as_str().unwrap();
            let expected = allowed.contains(&(kind, state));
            assert_eq!(decoded.is_ok(), expected, "{kind} with {state:?}");
            if let Ok(answer) = decoded {
                assert_eq!(serde_json::to_value(&answer).unwrap(), wire);
                decoded_pairs += 1;
            }
        }
    }
    assert_eq!(decoded_pairs, allowed.len());
}

#[test]
fn a_reconcile_that_queued_the_retry_says_so_and_needs_its_state() {
    // Arrange: a first attempt known not submitted for a reason that may pass is queued for
    // its one retry (R10), so the delivery is undispatched, not over.
    let queued = reconciled(json!({"kind": "notDelivered"}), json!("undispatched"));
    let mut without_state = queued.clone();
    without_state.as_object_mut().unwrap().remove("state");

    // Act
    let answer = serde_json::from_value::<WakeAnswer>(queued).unwrap();
    let missing = serde_json::from_value::<WakeAnswer>(without_state);

    // Assert
    let WakeAnswer::DeliveryReconciled(reconciliation) = answer else {
        panic!("a reconcile answer decodes as one");
    };
    assert_eq!(
        reconciliation.evidence(),
        &DeliveryEvidence::NotDelivered {}
    );
    assert_eq!(reconciliation.state(), WakeDeliveryState::Undispatched);
    assert!(missing.is_err(), "the state Central reached is required");
    assert!(
        super::DeliveryReconciliation::new(
            OPERATION.to_owned().try_into().unwrap(),
            DELIVERY.to_owned().try_into().unwrap(),
            DeliveryEvidence::AcceptedBySession {
                accepted_at: "2030-01-01T00:05:00Z".parse().unwrap(),
            },
            WakeDeliveryState::NotDelivered,
        )
        .is_err(),
        "a contradictory answer cannot be built either"
    );
}

#[test]
fn a_reconcile_answer_with_an_unknown_field_is_refused() {
    // Arrange
    let plain = reconciled(json!({"kind": "noEvidence"}), json!("uncertain"));
    let mut marked = plain.clone();
    marked["markDelivered"] = json!(true);

    // Act
    let accepted = serde_json::from_value::<WakeAnswer>(plain);
    let refused = serde_json::from_value::<WakeAnswer>(marked);

    // Assert
    assert!(accepted.is_ok());
    assert!(refused.is_err(), "the reconcile answer is closed");
}

const ALL_CLASSES: [&str; 6] = [
    "invalidRequest",
    "preconditionFailed",
    "operationConflict",
    "brieflyUnavailable",
    "partlyApplied",
    "uncertain",
];

const ALL_NEXT_ACTIONS: [WakeNextAction; 8] = [
    WakeNextAction::FixRequest,
    WakeNextAction::RefreshThenDecide,
    WakeNextAction::RetrySameOperation,
    WakeNextAction::RetryRequest,
    WakeNextAction::ShowOperation,
    WakeNextAction::UseSchedule,
    WakeNextAction::AskOwner,
    WakeNextAction::NoneNeeded,
];

fn class_wire(kind: &str) -> Value {
    match kind {
        "invalidRequest" => json!({"kind": kind, "field": "timing.at"}),
        "preconditionFailed" => json!({
            "kind": kind,
            "currentState": {"subject": "wake", "state": {"state": "cancelled"}},
            "requiredState": {"subject": "wake", "state": {"state": "active"}},
        }),
        _ => json!({"kind": kind}),
    }
}

/// The steps each class allows, as R12 states them: a field to fix, a state to refresh, a
/// conflict to look up, a passing outage to retry as is, and an operation whose outcome is
/// partly saved or unknown to look up first.
fn stated_next_actions(class: &str) -> &'static [WakeNextAction] {
    use WakeNextAction as Next;
    match class {
        "invalidRequest" => &[Next::FixRequest, Next::UseSchedule, Next::AskOwner],
        "preconditionFailed" => &[
            Next::RefreshThenDecide,
            Next::AskOwner,
            Next::UseSchedule,
            Next::NoneNeeded,
        ],
        "operationConflict" => &[Next::RefreshThenDecide, Next::ShowOperation, Next::AskOwner],
        "brieflyUnavailable" => &[Next::RetrySameOperation, Next::RetryRequest],
        "partlyApplied" => &[Next::ShowOperation, Next::RefreshThenDecide],
        _ => &[Next::ShowOperation],
    }
}

#[test]
fn an_error_decodes_only_with_a_next_action_its_class_allows() {
    // Arrange: every class beside every next action, at the extent the class states.
    let mut allowed_pairs = 0;
    for class in ALL_CLASSES {
        let decoded_class: WakeErrorClass = serde_json::from_value(class_wire(class)).unwrap();
        let extent = serde_json::to_value(decoded_class.what_changed()).unwrap();
        for action in ALL_NEXT_ACTIONS {
            let word = serde_json::to_value(action).unwrap();

            // Act
            let decoded = serde_json::from_value::<WakeOperationError>(error_wire(
                class_wire(class),
                extent.as_str().unwrap(),
                word.as_str().unwrap(),
            ));

            // Assert: the decoder and the class agree with the stated table; this error names
            // a write's operation id, so a plain resend is never offered for it.
            let stated = stated_next_actions(class).contains(&action);
            let for_a_write = stated && action != WakeNextAction::RetryRequest;
            assert_eq!(decoded.is_ok(), for_a_write, "{class} with {word}");
            assert_eq!(decoded_class.allows_next_action(action), stated);
            allowed_pairs += usize::from(stated);
        }
    }
    assert_eq!(allowed_pairs, 15);
    // An uncertain write is never retried blind nor called settled.
    for blind in [
        WakeNextAction::RetrySameOperation,
        WakeNextAction::NoneNeeded,
    ] {
        assert!(!WakeErrorClass::Uncertain {}.allows_next_action(blind));
        let cancel = operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}));
        assert!(
            WakeOperationError::about(
                &cancel,
                WakeErrorCode::OutcomeUnknown,
                WakeErrorStage::Link,
                WakeErrorClass::Uncertain {},
                blind,
            )
            .is_err(),
            "an uncertain error that says {blind:?} cannot be built"
        );
    }
}

#[test]
fn an_error_sends_the_caller_to_show_an_operation_only_when_it_names_one() {
    // Arrange: a wait and a read record no operation; a decoded error may omit its id.
    let wake_id: workspace_ids::WakeId = serde_json::from_value(json!(WAKE)).unwrap();
    let list = operation(json!({"kind": "list"}));
    let cancel = operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}));
    let named = error_wire(json!({"kind": "uncertain"}), "unknown", "showOperation");
    let mut null_id = named.clone();
    null_id["operationId"] = Value::Null;
    let mut absent_id = named.clone();
    absent_id.as_object_mut().unwrap().remove("operationId");
    let build = |about: &WakeOperation, class: WakeErrorClass| {
        WakeOperationError::about(
            about,
            WakeErrorCode::OutcomeUnknown,
            WakeErrorStage::Link,
            class,
            WakeNextAction::ShowOperation,
        )
    };
    let build_wait = |class: WakeErrorClass| {
        WakeOperationError::about_wait(
            &wake_id,
            WakeErrorCode::OutcomeUnknown,
            WakeErrorStage::Link,
            class,
            WakeNextAction::ShowOperation,
        )
    };

    // Act
    let uncertain_wait = build_wait(WakeErrorClass::Uncertain {});
    let conflicted_wait = build_wait(WakeErrorClass::OperationConflict {});
    let conflicted_list = build(&list, WakeErrorClass::OperationConflict {});
    let uncertain_cancel = build(&cancel, WakeErrorClass::Uncertain {});

    // Assert: a wait or a read never says to show an operation, in either constructor or on
    // the wire; a write that names its operation does.
    assert_eq!(uncertain_wait, Err(NextActionMismatch::NoOperationToShow));
    assert_eq!(conflicted_wait, Err(NextActionMismatch::NoOperationToShow));
    assert_eq!(conflicted_list, Err(NextActionMismatch::NoOperationToShow));
    assert!(uncertain_cancel.is_ok());
    assert!(serde_json::from_value::<WakeOperationError>(named).is_ok());
    for unnamed in [null_id, absent_id] {
        let refused = serde_json::from_value::<WakeOperationError>(unnamed.clone());
        assert!(
            refused.as_ref().is_err_and(|error| error
                .to_string()
                .contains("shows an operation the error does not name")),
            "{unnamed}: {refused:?}"
        );
    }
}

#[test]
fn a_resend_is_offered_only_in_the_form_the_request_can_be_resent() {
    // Arrange: a read and a first-fire wait carry no operation id; a write always does.
    let wake_id: workspace_ids::WakeId = serde_json::from_value(json!(WAKE)).unwrap();
    let show = operation(json!({"kind": "show", "wakeId": WAKE}));
    let cancel = operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}));
    let build = |about: &WakeOperation, action| {
        WakeOperationError::about(
            about,
            WakeErrorCode::CentralUnavailable,
            WakeErrorStage::Link,
            WakeErrorClass::BrieflyUnavailable {},
            action,
        )
    };
    let build_wait = |action| {
        WakeOperationError::about_wait(
            &wake_id,
            WakeErrorCode::WaitLimitReached,
            WakeErrorStage::Link,
            WakeErrorClass::BrieflyUnavailable {},
            action,
        )
    };
    let wire = |operation_id: Value, action: &str| {
        let mut wire = error_wire(json!({"kind": "brieflyUnavailable"}), "nothing", action);
        wire["operationId"] = operation_id;
        wire
    };
    let decode = |wire: Value| serde_json::from_value::<WakeOperationError>(wire);

    // Act and assert: a read or wait is sent again as is; a write only with its own id.
    assert_eq!(
        build_wait(WakeNextAction::RetrySameOperation),
        Err(NextActionMismatch::NoOperationToRetry)
    );
    assert_eq!(
        build(&show, WakeNextAction::RetrySameOperation),
        Err(NextActionMismatch::NoOperationToRetry)
    );
    assert!(build_wait(WakeNextAction::RetryRequest).is_ok());
    assert!(build(&show, WakeNextAction::RetryRequest).is_ok());
    assert_eq!(
        build(&cancel, WakeNextAction::RetryRequest),
        Err(NextActionMismatch::WriteNeedsItsOperationId)
    );
    assert!(build(&cancel, WakeNextAction::RetrySameOperation).is_ok());
    let unnamed_retry = decode(wire(Value::Null, "retrySameOperation"));
    assert!(
        unnamed_retry.as_ref().is_err_and(|error| error
            .to_string()
            .contains("resends an operation id the error does not name")),
        "{unnamed_retry:?}"
    );
    let mut absent = wire(Value::Null, "retrySameOperation");
    absent.as_object_mut().unwrap().remove("operationId");
    assert!(decode(absent).is_err());
    assert!(decode(wire(Value::Null, "retryRequest")).is_ok());
    assert!(decode(wire(json!(OPERATION), "retryRequest")).is_err());
    assert!(decode(wire(json!(OPERATION), "retrySameOperation")).is_ok());
}

#[test]
fn an_invalid_field_is_named_only_from_the_closed_list() {
    // Arrange: a known field, a short token shaped like a field name, and a message body.
    let known = json!({"kind": "invalidRequest", "field": "expiry.at"});
    let token = json!({"kind": "invalidRequest", "field": "ghpAbc123"});
    let body = json!({"kind": "invalidRequest", "field": "check.theBuild"});

    // Act
    let decoded = serde_json::from_value::<WakeErrorClass>(known);

    // Assert: only a field the wake requests have is ever named.
    assert_eq!(
        decoded.unwrap(),
        WakeErrorClass::InvalidRequest {
            field: super::WakeFieldName::ExpiryAt,
        }
    );
    assert!(serde_json::from_value::<WakeErrorClass>(token).is_err());
    assert!(serde_json::from_value::<WakeErrorClass>(body).is_err());
    assert_eq!(super::WakeFieldName::AfterCursor.as_str(), "afterCursor");
}
