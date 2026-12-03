//! An answer is taken only for the request it answers: a list page only when it is the page
//! asked for, within its limit, in ascending id order continuing forward, and every wake lies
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
        "latestChangeId": OTHER_OPERATION,
    })
}

fn operation(wire: Value) -> WakeOperation {
    serde_json::from_value(wire).unwrap()
}

fn answer(wire: Value) -> WakeAnswer {
    serde_json::from_value(wire).unwrap()
}

/// A first page at the default limit.
fn listed(wakes: Vec<Value>) -> WakeAnswer {
    listed_page(50, None, wakes)
}

fn listed_page(limit: u16, after_wake_id: Option<&str>, wakes: Vec<Value>) -> WakeAnswer {
    answer(json!({
        "kind": "listed", "limit": limit, "afterWakeId": after_wake_id, "wakes": wakes,
        "nextAfterWakeId": null,
    }))
}

#[test]
fn a_list_page_is_taken_only_for_the_page_asked_for() {
    // Arrange: a first page and its continuation after WAKE, two wakes each at most.
    let first = operation(json!({"kind": "list", "limit": 2})).subject();
    let continuation =
        operation(json!({"kind": "list", "limit": 2, "afterWakeId": WAKE})).subject();
    let active = json!({"state": "active"});
    let wake = |id: &str| summary(id, "provider/session-a", active.clone());
    let third = "019f0000-0000-7000-8000-000000000007";
    let fourth = "019f0000-0000-7000-8000-000000000008";

    // Act and assert: each page answers only its own request.
    assert!(listed_page(2, None, vec![wake(WAKE), wake(OTHER_WAKE)]).answers(&first));
    assert!(listed_page(2, Some(WAKE), vec![wake(OTHER_WAKE)]).answers(&continuation));
    assert!(
        !listed_page(2, None, vec![wake(WAKE), wake(OTHER_WAKE)]).answers(&continuation),
        "a first page is never taken for a continuation"
    );
    assert!(
        !listed_page(2, Some(WAKE), vec![wake(OTHER_WAKE)]).answers(&first),
        "a continuation is never taken for a first page"
    );
    assert!(
        !listed_page(2, Some(OTHER_WAKE), vec![wake(third)]).answers(&continuation),
        "a continuation after another wake is another page"
    );
    assert!(
        !listed_page(3, None, vec![wake(WAKE)]).answers(&first),
        "a page for another limit is another page"
    );
    assert!(
        !listed_page(2, None, vec![wake(WAKE), wake(OTHER_WAKE), wake(third)]).answers(&first),
        "a page longer than its limit is refused"
    );
    assert!(
        !listed_page(2, Some(WAKE), vec![wake(WAKE), wake(fourth)]).answers(&continuation),
        "a continuation never repeats the wake it continues after"
    );
    let mut without_page = first;
    without_page.page = None;
    assert!(!listed_page(2, None, vec![]).answers(&without_page));
}

#[test]
fn a_delivery_page_is_taken_only_for_the_page_asked_for() {
    // Arrange: a first page of WAKE's deliveries and its continuation after DELIVERY.
    let delivery_one = "019f0000-0000-7000-8000-000000000005";
    let delivery_two = "019f0000-0000-7000-8000-000000000009";
    let first = operation(json!({"kind": "deliveryList", "wakeId": WAKE, "limit": 1})).subject();
    let continuation = operation(json!({
        "kind": "deliveryList", "wakeId": WAKE, "limit": 1, "afterDeliveryId": delivery_one,
    }))
    .subject();
    let delivery = |id: &str| {
        json!({
            "deliveryId": id, "wakeId": WAKE, "occurrenceId": OTHER_OPERATION,
            "coveredThroughAt": "2030-01-01T00:15:00Z", "state": "accepted",
        })
    };
    let page = |limit: u16, after: Option<&str>, deliveries: Vec<Value>| {
        answer(json!({
            "kind": "deliveriesListed", "wakeId": WAKE, "limit": limit,
            "afterDeliveryId": after, "deliveries": deliveries, "nextAfterDeliveryId": null,
        }))
    };

    // Act and assert
    assert!(page(1, None, vec![delivery(delivery_one)]).answers(&first));
    assert!(page(1, Some(delivery_one), vec![delivery(delivery_two)]).answers(&continuation));
    assert!(
        !page(1, None, vec![delivery(delivery_one)]).answers(&continuation),
        "a first page is never taken for a continuation"
    );
    assert!(
        !page(
            1,
            None,
            vec![delivery(delivery_one), delivery(delivery_two)]
        )
        .answers(&first),
        "a page longer than its limit is refused"
    );
    assert!(
        !page(1, Some(delivery_one), vec![delivery(delivery_one)]).answers(&continuation),
        "a continuation never repeats the delivery it continues after"
    );
    assert!(!page(2, None, vec![]).answers(&first));
}

const A: &str = "019f0000-0000-7000-8000-0000000000a1";
const B: &str = "019f0000-0000-7000-8000-0000000000b2";
const C: &str = "019f0000-0000-7000-8000-0000000000c3";

/// One page of three items at most: the cursor it continued from, its items, its
/// continuation, and whether it may be taken.
struct PageCase {
    after: Option<&'static str>,
    items: &'static [&'static str],
    next: Option<&'static str>,
    taken: bool,
}

const fn page_case(
    after: Option<&'static str>,
    items: &'static [&'static str],
    next: Option<&'static str>,
    taken: bool,
) -> PageCase {
    PageCase {
        after,
        items,
        next,
        taken,
    }
}

/// Pages with A < B < C. A page keeps ascending id order above its cursor; its continuation is
/// at or above its last item, or on an empty page above its cursor. So a page never repeats or
/// rewinds, and no chain of empty pages loops back (after A to B, then after B back to A).
const CONTINUATIONS: [PageCase; 16] = [
    page_case(Some(A), &[B], Some(A), false),
    page_case(Some(A), &[], Some(A), false),
    page_case(Some(A), &[B, C], Some(B), false),
    page_case(Some(A), &[B], Some(B), true),
    page_case(Some(A), &[B, C], Some(C), true),
    page_case(Some(A), &[], Some(B), true),
    page_case(Some(B), &[], Some(A), false),
    page_case(Some(A), &[B], None, true),
    page_case(Some(A), &[A], None, false),
    page_case(Some(B), &[A], None, false),
    page_case(Some(A), &[C, B], None, false),
    page_case(Some(A), &[B, B], None, false),
    page_case(None, &[B, A], None, false),
    page_case(None, &[A, B], Some(A), false),
    page_case(None, &[A, B], Some(B), true),
    page_case(None, &[A, B], Some(C), true),
];

#[test]
fn a_wake_page_is_taken_only_when_it_keeps_ascending_order() {
    // Arrange
    let wake = |id: &str| summary(id, "provider/session-a", json!({"state": "active"}));

    for PageCase {
        after,
        items,
        next,
        taken,
    } in CONTINUATIONS
    {
        let request =
            operation(json!({"kind": "list", "limit": 3, "afterWakeId": after})).subject();

        // Act
        let page = answer(json!({
            "kind": "listed", "limit": 3, "afterWakeId": after,
            "wakes": items.iter().map(|id| wake(id)).collect::<Vec<_>>(), "nextAfterWakeId": next,
        }));

        // Assert
        assert_eq!(
            page.answers(&request),
            taken,
            "after {after:?}: {items:?} then {next:?}"
        );
    }
}

#[test]
fn a_delivery_page_is_taken_only_when_it_keeps_ascending_order() {
    // Arrange
    let delivery = |id: &str| {
        json!({
            "deliveryId": id, "wakeId": WAKE, "occurrenceId": OTHER_OPERATION,
            "coveredThroughAt": "2030-01-01T00:15:00Z", "state": "accepted",
        })
    };

    for PageCase {
        after,
        items,
        next,
        taken,
    } in CONTINUATIONS
    {
        let request = operation(json!({
            "kind": "deliveryList", "wakeId": WAKE, "limit": 3, "afterDeliveryId": after,
        }))
        .subject();

        // Act
        let page = answer(json!({
            "kind": "deliveriesListed", "wakeId": WAKE, "limit": 3, "afterDeliveryId": after,
            "deliveries": items.iter().map(|id| delivery(id)).collect::<Vec<_>>(),
            "nextAfterDeliveryId": next,
        }));

        // Assert
        assert_eq!(
            page.answers(&request),
            taken,
            "after {after:?}: {items:?} then {next:?}"
        );
    }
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
    let paused_a = summary(
        "019f0000-0000-7000-8000-000000000007",
        "provider/session-a",
        json!({"state": "paused"}),
    );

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
    let page = |wake: Value| {
        json!({
            "kind": "listed", "limit": 50, "afterWakeId": null, "wakes": [wake],
            "nextAfterWakeId": null,
        })
    };
    let without_text = summary(WAKE, "provider/session-a", json!({"state": "active"}));
    let shown = json!({
        "kind": "shown",
        "wake": summary(WAKE, "provider/session-a", json!({"state": "active"})),
        "text": SECRET_TEXT,
    });

    // Act
    let refused = serde_json::from_value::<WakeAnswer>(page(with_text));
    let accepted = serde_json::from_value::<WakeAnswer>(page(without_text.clone()));
    let clean = listed(vec![without_text]);
    let decoded_show = answer(shown.clone());

    // Assert: a page with a text field is refused, a page carries none, and show carries it.
    assert!(refused.is_err(), "a listed wake has no text field");
    assert!(
        accepted.is_ok(),
        "the same page without the text field decodes"
    );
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
        (
            CancelDeliveryOutcome::DiscardedPossiblyDelivered,
            "discardedPossiblyDelivered",
        ),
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

#[test]
fn a_finished_answer_is_taken_only_for_the_lifecycle_command_it_names() {
    // Arrange: a pause Central answered by finishing the wake on its time limit.
    let finished = |requested: &str, operation_id: &str, wake_id: &str| {
        answer(json!({
            "kind": "finished", "operationId": operation_id, "requested": requested,
            "wakeId": wake_id, "reason": "timeLimit", "latestChangeId": OTHER_OPERATION,
            "deliveryOutcome": "noDelivery",
        }))
    };
    let request = |kind: &str| {
        operation(json!({"kind": kind, "operationId": OPERATION, "wakeId": WAKE})).subject()
    };

    // Act and assert: the command, its operation and its wake must all be the request's.
    for command in ["pause", "resume", "cancel"] {
        assert!(finished(command, OPERATION, WAKE).answers(&request(command)));
        assert!(!finished(command, OTHER_OPERATION, WAKE).answers(&request(command)));
        assert!(!finished(command, OPERATION, OTHER_WAKE).answers(&request(command)));
    }
    assert!(!finished("pause", OPERATION, WAKE).answers(&request("resume")));
    assert!(!finished("cancel", OPERATION, WAKE).answers(&request("pause")));
    let send = operation(json!({
        "kind": "send", "operationId": OPERATION, "target": session("provider/target"),
        "timing": {"kind": "after", "seconds": 300}, "expiry": {"kind": "none"},
        "text": "check", "deliveryMode": "queue", "onExisting": "refuse",
    }));
    assert!(!finished("pause", OPERATION, WAKE).answers(&send.subject()));
    assert!(
        serde_json::from_value::<WakeAnswer>(json!({
            "kind": "finished", "operationId": OPERATION, "requested": "send", "wakeId": WAKE,
            "reason": "timeLimit", "latestChangeId": OTHER_OPERATION,
            "deliveryOutcome": "noDelivery",
        }))
        .is_err(),
        "only a pause, resume or cancel can be answered finished"
    );
    assert_eq!(
        finished("resume", OPERATION, WAKE)
            .recorded_operation_id()
            .map(|id| id.as_str()),
        Some(OPERATION)
    );
}
