//! A decoded wake request, answer or error never holds a contradiction: no extra field on a
//! field-less expiry, no error that drops an identity its request named, no error whose
//! `whatChanged` disagrees with its class, and no reconcile answer whose state disagrees with
//! its evidence.
use super::{
    DeliveryEvidence, WakeAnswer, WakeChangeExtent, WakeDeliveryState, WakeErrorClass,
    WakeErrorCode, WakeErrorStage, WakeNextAction, WakeOperation, WakeOperationError,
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

fn unavailable(about: &WakeOperation) -> WakeOperationError {
    WakeOperationError::about(
        about,
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetrySameOperation,
    )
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

fn error_wire(class: Value, what_changed: &str) -> Value {
    json!({
        "code": "outcomeUnknown",
        "stage": "link",
        "class": class,
        "wakeId": WAKE,
        "deliveryId": null,
        "operationId": OPERATION,
        "whatChanged": what_changed,
        "nextAction": "showOperation",
    })
}

#[test]
fn an_error_whose_what_changed_contradicts_its_class_is_refused() {
    // Arrange: every class beside every extent.
    let classes = [
        json!({"kind": "invalidRequest", "field": "timing.at"}),
        json!({"kind": "operationConflict"}),
        json!({"kind": "brieflyUnavailable"}),
        json!({"kind": "partlyApplied"}),
        json!({"kind": "uncertain"}),
    ];
    for class in classes {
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

#[test]
fn a_reconcile_answer_takes_its_state_from_its_evidence_and_refuses_a_separate_one() {
    // Arrange
    let answer = |evidence: Value| {
        json!({
            "kind": "deliveryReconciled",
            "operationId": OPERATION,
            "deliveryId": DELIVERY,
            "evidence": evidence,
        })
    };
    let accepted = json!({"kind": "acceptedBySession", "acceptedAt": "2030-01-01T00:05:00Z"});
    let mut contradictory = answer(accepted.clone());
    contradictory["state"] = json!("notDelivered");

    // Act
    let decoded = [
        accepted,
        json!({"kind": "notDelivered"}),
        json!({"kind": "noEvidence"}),
    ]
    .map(|evidence| serde_json::from_value::<WakeAnswer>(answer(evidence)).unwrap());
    let refused = serde_json::from_value::<WakeAnswer>(contradictory);

    // Assert
    let states = decoded.map(|answer| match answer {
        WakeAnswer::DeliveryReconciled { evidence, .. } => Some(evidence.resulting_state()),
        WakeAnswer::Created { .. }
        | WakeAnswer::Listed { .. }
        | WakeAnswer::Shown { .. }
        | WakeAnswer::Cancelled { .. }
        | WakeAnswer::Paused { .. }
        | WakeAnswer::Resumed { .. }
        | WakeAnswer::DeliveriesListed { .. }
        | WakeAnswer::DeliveryShown { .. }
        | WakeAnswer::DeliveryDiscarded { .. }
        | WakeAnswer::OperationShown { .. } => None,
    });
    assert_eq!(
        states,
        [
            Some(WakeDeliveryState::Accepted),
            Some(WakeDeliveryState::NotDelivered),
            Some(WakeDeliveryState::Uncertain),
        ]
    );
    assert!(
        refused.is_err(),
        "no separate state can contradict the evidence"
    );
    assert_eq!(
        DeliveryEvidence::NoEvidence {}.resulting_state(),
        WakeDeliveryState::Uncertain
    );
}
