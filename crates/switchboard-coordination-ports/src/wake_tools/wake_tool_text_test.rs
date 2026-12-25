//! The plain-text renderings say what the wire says: a page names how to continue, a
//! delivery that may have reached the session is never called undelivered, a cancel says
//! what became of the delivery, and an operation lookup says what Central recorded.
use super::super::WakeToolResult;
use super::wake_answer_text;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use workspace_model::s4a_wake_wire::WakeAnswer;

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const NEXT_WAKE: &str = "019f0000-0000-7000-8000-000000000004";
const DELIVERY: &str = "019f0000-0000-7000-8000-000000000005";
const NEXT_DELIVERY: &str = "019f0000-0000-7000-8000-000000000007";
const OCCURRENCE: &str = "019f0000-0000-7000-8000-000000000008";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn text_of(answer: Value) -> String {
    wake_answer_text(&WakeToolResult::Returned(
        serde_json::from_value::<WakeAnswer>(answer).unwrap(),
    ))
}

fn summary() -> Value {
    json!({
        "wakeId": WAKE,
        "creator": {"kind": "owner", "personId": OPERATION},
        "target": {"machineId": MACHINE, "sessionId": "provider/session-1"},
        "deliveryMode": "auto",
        "generationGuard": null,
        "timing": {"kind": "interval", "seconds": 900},
        "createdAt": "2030-01-01T00:00:00Z",
        "expiresAt": "2030-01-02T00:00:00Z",
        "state": {"state": "active"},
        "nextDueAt": "2030-01-01T00:15:00Z",
        "firstFire": null,
        "latestDelivery": null,
        "latestChangeId": NEXT_DELIVERY,
    })
}

fn delivery(state: &str) -> Value {
    json!({
        "deliveryId": DELIVERY,
        "wakeId": WAKE,
        "occurrenceId": OCCURRENCE,
        "coveredThroughAt": "2030-01-01T00:15:00Z",
        "state": state,
    })
}

#[test]
fn a_page_names_how_to_continue_when_central_has_more() {
    // Act
    let page = |next: Option<&str>| {
        text_of(json!({
            "kind": "listed", "limit": 50, "afterWakeId": null, "wakes": [summary()],
            "nextAfterWakeId": next,
        }))
    };
    let more = page(Some(NEXT_WAKE));
    let last = page(None);
    let more_deliveries = text_of(json!({
        "kind": "deliveriesListed", "wakeId": WAKE, "limit": 50, "afterDeliveryId": null,
        "deliveries": [delivery("accepted")], "nextAfterDeliveryId": NEXT_DELIVERY,
    }));

    // Assert
    assert!(
        more.ends_with(&format!("continue with afterWakeId {NEXT_WAKE}.")),
        "{more}"
    );
    assert!(more.starts_with(WAKE), "{more}");
    assert!(!last.contains("afterWakeId"), "{last}");
    assert!(
        more_deliveries.ends_with(&format!("continue with afterDeliveryId {NEXT_DELIVERY}.")),
        "{more_deliveries}"
    );
}

#[test]
fn a_shown_wake_names_the_change_to_send_as_expected_change_id() {
    // Act
    let shown = text_of(json!({"kind": "shown", "wake": summary(), "text": "check the build"}));

    // Assert
    assert!(
        shown.contains(&format!(
            "change {NEXT_DELIVERY} (send as expectedChangeId)"
        )),
        "{shown}"
    );
}

#[test]
fn only_an_undelivered_queue_wake_suggests_auto_or_steer() {
    fn render(mode: &str, state: &str) -> [String; 2] {
        let mut wake = summary();
        wake["deliveryMode"] = json!(mode);
        wake["latestDelivery"] = delivery(state);
        [
            text_of(json!({"kind": "shown", "wake": wake, "text": "check the build"})),
            text_of(json!({"kind": "listed", "limit": 50, "afterWakeId": null,
                "wakes": [wake], "nextAfterWakeId": null})),
        ]
    }
    for line in render("queue", "notDelivered") {
        assert!(line.contains("Not delivered. If the session is open, it probably has no queue of its own: a Claude terminal has none. Send the wake again with `auto`, or with `steer` for a running turn."), "{line}");
    }
    let unchanged = render("auto", "notDelivered");
    assert_eq!(
        unchanged,
        [
            format!(
                "Wake {WAKE} · next due 2030-01-01T00:15:00+00:00 · change {NEXT_DELIVERY} (send as expectedChangeId)\ncheck the build"
            ),
            format!("{WAKE} · next due 2030-01-01T00:15:00+00:00"),
        ]
    );
    assert_eq!(unchanged, render("auto", "accepted"));
    assert_eq!(unchanged, render("steer", "notDelivered"));
    assert_eq!(unchanged, render("queue", "accepted"));
    assert!(
        unchanged
            .iter()
            .all(|line| !line.contains("Send the wake again"))
    );
}

#[test]
fn a_finished_answer_says_the_command_was_not_done_and_why_the_wake_ended() {
    // Act
    let finished = |requested: &str, reason: &str| {
        text_of(json!({
            "kind": "finished", "operationId": OPERATION, "requested": requested,
            "wakeId": WAKE, "reason": reason, "latestChangeId": NEXT_DELIVERY,
            "deliveryOutcome": "dropped",
        }))
    };
    let paused = finished("pause", "timeLimit");
    let resumed = finished("resume", "completed");

    // Assert
    assert!(
        paused.starts_with(&format!("Wake {WAKE} was not paused")),
        "{paused}"
    );
    assert!(paused.contains("its end time had come"), "{paused}");
    assert!(resumed.contains("was not resumed"), "{resumed}");
    assert!(resumed.contains("no occurrence was left"), "{resumed}");
    for text in [&paused, &resumed] {
        assert!(text.contains(&format!("change {NEXT_DELIVERY}")), "{text}");
        assert!(text.contains("Nothing more will fire"), "{text}");
    }
}

#[test]
fn a_delivery_that_may_have_reached_the_session_is_never_called_undelivered() {
    // Act
    let possibly = text_of(json!({
        "kind": "deliveryDiscarded", "operationId": OPERATION, "deliveryId": DELIVERY,
        "possiblyDelivered": true,
    }));
    let never = text_of(json!({
        "kind": "deliveryDiscarded", "operationId": OPERATION, "deliveryId": DELIVERY,
        "possiblyDelivered": false,
    }));
    let shown = text_of(json!({
        "kind": "deliveryShown", "delivery": delivery("discardedPossiblyDelivered"),
    }));

    // Assert
    for warned in [&possibly, &shown] {
        assert!(warned.contains("may already have"), "{warned}");
        assert!(!warned.contains("not delivered"), "{warned}");
        assert!(!warned.contains("never reached"), "{warned}");
    }
    assert!(never.contains("never reached the session"), "{never}");
    assert!(!never.contains("may already have"), "{never}");
}

#[test]
fn a_cancel_says_what_became_of_the_latest_delivery() {
    // Arrange
    let outcomes = [
        "noDelivery",
        "stillPending",
        "dropped",
        "handoffInFlight",
        "possiblyDelivered",
        "alreadyAccepted",
        "notDelivered",
        "discardedPossiblyDelivered",
    ];
    let mut words = BTreeSet::new();

    for outcome in outcomes {
        // Act
        let text = text_of(json!({
            "kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE,
            "deliveryOutcome": outcome,
        }));

        // Assert: one distinct sentence per outcome, after the cancel itself.
        assert!(
            text.starts_with(&format!("Cancelled wake {WAKE}. ")),
            "{text}"
        );
        assert!(words.insert(text), "{outcome} has its own words");
    }
    let in_flight = text_of(json!({
        "kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE,
        "deliveryOutcome": "handoffInFlight",
    }));
    assert!(in_flight.contains("may still accept it"), "{in_flight}");
    let accepted = text_of(json!({
        "kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE,
        "deliveryOutcome": "alreadyAccepted",
    }));
    assert!(accepted.contains("not recalled"), "{accepted}");
    // A discard after an uncertain hand-off is never worded as an ending without delivery.
    let discarded = text_of(json!({
        "kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE,
        "deliveryOutcome": "discardedPossiblyDelivered",
    }));
    assert!(
        discarded.contains(
            "discarded after an uncertain hand-off; the session may already have received it"
        ),
        "{discarded}"
    );
    assert!(
        !discarded.contains("without reaching the session"),
        "{discarded}"
    );
}

#[test]
fn a_creation_receipt_confirms_the_arrangement_and_never_states_delivery() {
    // Arrange: the receipt a send returns, and returns again for a repeat of that send after
    // the wake has fired.
    let created = json!({
        "kind": "created", "wakeId": WAKE, "operationId": OPERATION, "deliveryMode": "auto",
        "timing": {"kind": "after", "seconds": 600}, "nextDueAt": "2030-01-01T00:10:00Z",
        "expiresAt": "2030-01-02T00:10:00Z", "replacedWakeId": null,
    });

    // Act
    let receipt = text_of(created);

    // Assert
    assert!(
        receipt.starts_with(&format!(
            "Arranged wake {WAKE}: due 2030-01-01T00:10:00+00:00, ends 2030-01-02T00:10:00+00:00."
        )),
        "{receipt}"
    );
    assert!(!receipt.contains("Nothing is delivered yet"), "{receipt}");
    assert!(
        receipt.contains("confirms the arrangement only, never delivery or acceptance"),
        "{receipt}"
    );
    assert!(
        receipt.contains("wake_show or wake_delivery_list for current delivery status"),
        "{receipt}"
    );
    assert!(
        receipt.ends_with(&format!("Operation id {OPERATION}.")),
        "{receipt}"
    );
}

#[test]
fn an_operation_lookup_says_what_central_recorded() {
    // Arrange
    let lookup = |status: Value| {
        text_of(json!({"kind": "operationShown", "operationId": OPERATION, "status": status}))
    };
    let created = json!({
        "kind": "created", "wakeId": WAKE, "operationId": OPERATION, "deliveryMode": "auto",
        "timing": {"kind": "after", "seconds": 600}, "nextDueAt": "2030-01-01T00:10:00Z",
        "expiresAt": "2030-01-02T00:10:00Z", "replacedWakeId": null,
    });

    let cancelled = json!({
        "kind": "cancelled", "operationId": OPERATION, "wakeId": WAKE,
        "deliveryOutcome": "handoffInFlight",
    });

    // Act
    let applied = lookup(json!({"status": "applied", "answer": created}));
    let applied_cancel = lookup(json!({"status": "applied", "answer": cancelled}));
    let in_progress = lookup(json!({"status": "inProgress", "kind": "send"}));
    let missing = lookup(json!({"status": "notFound"}));

    // Assert: the recorded creation names the wake it made, as a receipt from the past that
    // never states the delivery's status now.
    assert!(
        applied.starts_with(&format!(
            "Recorded receipt for operation {OPERATION}: wake {WAKE} was arranged for \
             2030-01-01T00:10:00+00:00"
        )),
        "{applied}"
    );
    assert!(applied.contains("current delivery status"), "{applied}");
    assert!(!applied.contains("Nothing is delivered yet"), "{applied}");
    assert!(
        applied_cancel.starts_with(&format!("Recorded receipt for operation {OPERATION}, as")),
        "{applied_cancel}"
    );
    assert!(in_progress.contains("still being applied"), "{in_progress}");
    assert!(missing.contains("no record"), "{missing}");
}

#[test]
fn an_uncertain_lookup_points_to_what_the_caller_can_show() {
    // Arrange
    let uncertain = |kind: &str| {
        text_of(json!({
            "kind": "operationShown", "operationId": OPERATION,
            "status": {"status": "uncertain", "kind": kind},
        }))
    };

    // Act
    let send = uncertain("send");
    let cancel = uncertain("cancel");
    let discard = uncertain("deliveryDiscard");

    // Assert: a lost send names no wake, so the caller lists wakes, never shows one.
    for text in [&send, &cancel, &discard] {
        assert!(text.contains("cannot tell"), "{text}");
        assert!(text.contains("wake_operation_show again later"), "{text}");
    }
    assert!(send.contains("wake_list"), "{send}");
    assert!(!send.contains("wake_show"), "{send}");
    assert!(
        cancel.contains("wake_show for the wake it named"),
        "{cancel}"
    );
    assert!(
        discard.contains("wake_delivery_show for the delivery it named"),
        "{discard}"
    );
}
