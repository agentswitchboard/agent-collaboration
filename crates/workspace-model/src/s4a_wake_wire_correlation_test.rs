//! An answer is taken only for the request it answers: a list page only when every wake lies
//! inside the filters asked for, and an operation lookup only when what it reports is about
//! the operation looked up. A lost creation is recovered whole from the lookup, and a list
//! never carries a wake's saved text.
use super::{
    CancelDeliveryOutcome, WakeAnswer, WakeErrorClass, WakeErrorCode, WakeErrorStage,
    WakeNextAction, WakeOperation, WakeOperationError, WakeOperationKind, WakeOperationStatus,
};
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER_OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const OTHER_WAKE: &str = "019f0000-0000-7000-8000-000000000004";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";
const SECRET_TEXT: &str = "PRIVATE-INSTRUCTIONS-check-the-build";

fn session(name: &str) -> Value {
    json!({"machineId": MACHINE, "sessionId": name})
}

/// A wake as a list or a show carries it, without its saved text.
fn summary(wake_id: &str, target: &str, state: Value) -> Value {
    json!({
        "wakeId": wake_id,
        "creator": {"kind": "session", "session": session("provider/creator")},
        "target": session(target),
        "deliveryMode": "auto",
        "generationGuard": null,
        "timing": {"kind": "interval", "seconds": 900},
        "createdAt": "2030-01-01T00:00:00Z",
        "expiresAt": "2030-01-02T00:00:00Z",
        "state": state,
        "nextDueAt": "2030-01-01T00:15:00Z",
        "firstFire": null,
        "latestDelivery": null,
    })
}

fn operation(wire: Value) -> WakeOperation {
    serde_json::from_value(wire).unwrap()
}

fn answer(wire: Value) -> WakeAnswer {
    serde_json::from_value(wire).unwrap()
}

fn listed(wakes: Vec<Value>) -> WakeAnswer {
    answer(json!({"kind": "listed", "wakes": wakes, "nextAfterWakeId": null}))
}

#[test]
fn a_list_page_is_taken_only_when_every_wake_lies_inside_its_filters() {
    // Arrange: a list filtered to session A's active wakes.
    let filtered = operation(json!({
        "kind": "list", "state": "active", "target": session("provider/session-a"),
    }));
    let unfiltered = operation(json!({"kind": "list"}));
    let active = json!({"state": "active"});
    let a = summary(WAKE, "provider/session-a", active.clone());
    let b = summary(OTHER_WAKE, "provider/session-b", active);
    let paused_a = summary(OTHER_WAKE, "provider/session-a", json!({"state": "paused"}));

    // Act and assert: session B's wake, or a paused one, is never taken for A's active page.
    assert!(listed(vec![a.clone()]).answers(&filtered.subject()));
    assert!(listed(vec![]).answers(&filtered.subject()));
    assert!(!listed(vec![a.clone(), b.clone()]).answers(&filtered.subject()));
    assert!(!listed(vec![paused_a.clone()]).answers(&filtered.subject()));
    assert!(listed(vec![a, b, paused_a]).answers(&unfiltered.subject()));
    let mut subject_without_filter = filtered.subject();
    subject_without_filter.list_filter = None;
    assert!(
        !listed(vec![]).answers(&subject_without_filter),
        "a list subject always names its filters"
    );
}

#[test]
fn a_list_never_carries_saved_text_and_only_show_does() {
    // Arrange
    let mut with_text = summary(WAKE, "provider/session-a", json!({"state": "active"}));
    with_text["text"] = json!(SECRET_TEXT);
    let page = json!({"kind": "listed", "wakes": [with_text.clone()], "nextAfterWakeId": null});
    let shown = json!({
        "kind": "shown",
        "wake": summary(WAKE, "provider/session-a", json!({"state": "active"})),
        "text": SECRET_TEXT,
    });

    // Act
    let refused = serde_json::from_value::<WakeAnswer>(page);
    let clean = listed(vec![summary(
        WAKE,
        "provider/session-a",
        json!({"state": "active"}),
    )]);
    let decoded_show = answer(shown.clone());

    // Assert: a page with a text field is refused, a page carries none, and show carries it.
    assert!(refused.is_err(), "a listed wake has no text field");
    assert!(!serde_json::to_string(&clean).unwrap().contains("\"text\""));
    let listed_schema = serde_json::to_value(schemars::schema_for!(super::WakeSummaryView));
    assert!(listed_schema.unwrap()["properties"].get("text").is_none());
    assert_eq!(serde_json::to_value(&decoded_show).unwrap(), shown);
    assert!(decoded_show.answers(&operation(json!({"kind": "show", "wakeId": WAKE})).subject()));
}

fn created(operation_id: &str) -> Value {
    json!({
        "kind": "created",
        "wakeId": WAKE,
        "operationId": operation_id,
        "deliveryMode": "auto",
        "timing": {"kind": "after", "seconds": 600},
        "nextDueAt": "2030-01-01T00:10:00Z",
        "expiresAt": "2030-01-02T00:10:00Z",
        "replacedWakeId": null,
    })
}

fn shown_operation(status: Value) -> WakeAnswer {
    answer(json!({"kind": "operationShown", "operationId": OPERATION, "status": status}))
}

#[test]
fn an_operation_lookup_recovers_a_lost_creation_and_reports_every_status() {
    // Arrange
    let lookup = operation(json!({"kind": "operationShow", "operationId": OPERATION}));
    let subject = lookup.subject();
    let applied = shown_operation(json!({"status": "applied", "answer": created(OPERATION)}));

    // Act and assert: the recorded creation answer carries the wake id and receipt.
    assert!(applied.answers(&subject));
    let WakeAnswer::OperationShown {
        status: WakeOperationStatus::Applied { answer: recorded },
        ..
    } = &applied
    else {
        panic!("an applied lookup decodes as one");
    };
    let WakeAnswer::Created { wake_id, .. } = recorded.as_ref() else {
        panic!("the recorded answer is the creation");
    };
    assert_eq!(wake_id.as_str(), WAKE);

    for status in [
        json!({"status": "inProgress", "kind": "send"}),
        json!({"status": "uncertain", "kind": "cancel"}),
        json!({"status": "notFound"}),
    ] {
        assert!(
            shown_operation(status.clone()).answers(&subject),
            "{status}"
        );
    }
}

fn failed_status(operation_id: &str) -> Value {
    let cancel = operation(json!({"kind": "cancel", "operationId": operation_id, "wakeId": WAKE}));
    let error = WakeOperationError::about(
        &cancel,
        WakeErrorCode::OutcomeUnknown,
        WakeErrorStage::Link,
        WakeErrorClass::Uncertain {},
        WakeNextAction::ShowOperation,
    )
    .unwrap();
    json!({"status": "failed", "error": error})
}

#[test]
fn an_operation_lookup_is_refused_when_it_reports_another_operation() {
    // Arrange
    let subject = operation(json!({"kind": "operationShow", "operationId": OPERATION})).subject();
    let cancelled_elsewhere = json!({
        "kind": "cancelled", "operationId": OTHER_OPERATION, "wakeId": WAKE,
        "deliveryOutcome": "dropped",
    });

    // Act and assert: a failure, a recorded answer or a read naming another operation is not
    // this operation's status.
    assert!(shown_operation(failed_status(OPERATION)).answers(&subject));
    assert!(!shown_operation(failed_status(OTHER_OPERATION)).answers(&subject));
    assert!(
        !shown_operation(json!({"status": "applied", "answer": created(OTHER_OPERATION)}))
            .answers(&subject)
    );
    assert!(
        !shown_operation(json!({"status": "applied", "answer": cancelled_elsewhere}))
            .answers(&subject)
    );
    let read = json!({"kind": "shown", "wake": summary(WAKE, "provider/a", json!({"state": "active"})), "text": "x"});
    assert!(!shown_operation(json!({"status": "applied", "answer": read})).answers(&subject));
    assert!(
        !shown_operation(json!({"status": "inProgress", "kind": "list"})).answers(&subject),
        "only writes are recorded"
    );
}

#[test]
fn a_cancel_names_what_became_of_the_latest_delivery() {
    // Arrange
    let words = [
        (CancelDeliveryOutcome::NoDelivery, "noDelivery"),
        (CancelDeliveryOutcome::StillPending, "stillPending"),
        (CancelDeliveryOutcome::Dropped, "dropped"),
        (CancelDeliveryOutcome::HandoffInFlight, "handoffInFlight"),
        (
            CancelDeliveryOutcome::PossiblyDelivered,
            "possiblyDelivered",
        ),
        (CancelDeliveryOutcome::AlreadyAccepted, "alreadyAccepted"),
        (CancelDeliveryOutcome::NotDelivered, "notDelivered"),
    ];
    let cancel = operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}));

    for (outcome, word) in words {
        // Act
        let cancelled = answer(json!({
            "kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE,
            "deliveryOutcome": word,
        }));

        // Assert
        assert_eq!(serde_json::to_value(outcome).unwrap(), json!(word));
        assert!(cancelled.answers(&cancel.subject()));
    }
    assert!(
        serde_json::from_value::<WakeAnswer>(
            json!({"kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE})
        )
        .is_err(),
        "a cancel always says what became of the delivery"
    );
    assert_eq!(WakeOperationKind::Cancel, cancel.kind());
}
