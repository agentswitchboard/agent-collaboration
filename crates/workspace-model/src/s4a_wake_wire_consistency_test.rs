//! A decoded wake request, answer or error never holds a contradiction: no extra field on a
//! field-less expiry, no error that drops an identity its request named, no error whose
//! `whatChanged` disagrees with its class, and no reconcile answer whose state is one its
//! evidence cannot leave (while a queued retry stays reportable).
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

fn reconciled(evidence: Value, state: Value) -> Value {
    json!({
        "kind": "deliveryReconciled",
        "operationId": OPERATION,
        "deliveryId": DELIVERY,
        "evidence": evidence,
        "state": state,
    })
}

const ALL_STATES: [WakeDeliveryState; 5] = [
    WakeDeliveryState::Undispatched,
    WakeDeliveryState::Dispatching,
    WakeDeliveryState::Uncertain,
    WakeDeliveryState::Accepted,
    WakeDeliveryState::NotDelivered,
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
