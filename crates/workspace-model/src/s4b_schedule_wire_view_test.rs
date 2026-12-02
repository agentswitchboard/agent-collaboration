//! Tier 1: a schedule or run page is taken only when its continuation moves forward, never
//! back to the cursor it came from or into the page itself; and a schedule view has a next due
//! time on the UTC five-minute grid exactly when it is active, whether it is decoded inside an
//! answer or built from its parts.
use super::list_tests::summary;
use super::tests::run_view;
use super::{
    ScheduleAnswer, ScheduleOperation, ScheduleSummaryParts, ScheduleSummaryView,
    ScheduleViewMismatch,
};
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const A: &str = "019f0000-0000-7000-8000-0000000000a1";
const B: &str = "019f0000-0000-7000-8000-0000000000b2";
const C: &str = "019f0000-0000-7000-8000-0000000000c3";

fn operation(wire: Value) -> ScheduleOperation {
    serde_json::from_value(wire).unwrap()
}

/// Pages after A, three items at most: each case names its items and its continuation, and
/// whether the page may be taken. A continuation that is the cursor it came from repeats the
/// page forever; one that is an item before the last rewinds into it.
const CONTINUATIONS: [(&[&str], Option<&str>, bool); 7] = [
    (&[B], Some(A), false),
    (&[], Some(A), false),
    (&[B, C], Some(B), false),
    (&[B], Some(B), true),
    (&[B, C], Some(C), true),
    (&[], Some(B), true),
    (&[B], None, true),
];

#[test]
fn a_schedule_page_is_taken_only_when_its_continuation_moves_forward() {
    // Arrange
    let after_a = operation(json!({"kind": "list", "limit": 3, "afterScheduleId": A})).subject();
    let schedule = |id: &str| summary(id, "provider/a", "active", "provider/c");

    for (items, next, taken) in CONTINUATIONS {
        // Act
        let page: ScheduleAnswer = serde_json::from_value(json!({
            "kind": "listed", "limit": 3, "afterScheduleId": A,
            "schedules": items.iter().map(|id| schedule(id)).collect::<Vec<_>>(),
            "nextAfterScheduleId": next,
        }))
        .unwrap();

        // Assert
        assert_eq!(page.answers(&after_a), taken, "{items:?} then {next:?}");
    }
}

#[test]
fn a_run_page_is_taken_only_when_its_continuation_moves_forward() {
    // Arrange
    let after_a = operation(json!({"kind": "runsList", "limit": 3, "afterRunId": A})).subject();
    let run = |id: &str| {
        let mut view = run_view("due", &[]);
        view["runId"] = json!(id);
        view
    };

    for (items, next, taken) in CONTINUATIONS {
        // Act
        let page: ScheduleAnswer = serde_json::from_value(json!({
            "kind": "runsListed", "limit": 3, "afterRunId": A,
            "runs": items.iter().map(|id| run(id)).collect::<Vec<_>>(), "nextAfterRunId": next,
        }))
        .unwrap();

        // Assert
        assert_eq!(page.answers(&after_a), taken, "{items:?} then {next:?}");
    }
}

/// A schedule in `state` whose next due time is `next_due`.
fn view(state: &str, next_due: Value) -> Value {
    let mut wire = summary(SCHEDULE, "provider/a", state, "provider/c");
    wire["nextDueAt"] = next_due;
    wire
}

#[test]
fn a_schedule_view_has_a_next_due_time_on_the_grid_exactly_when_it_is_active() {
    // Arrange: every state beside no due time, a grid mark, an off-grid minute and a time
    // with a fraction of a second.
    let on_grid = json!("2030-01-01T10:15:00Z");
    let cases = [
        ("active", on_grid.clone(), None),
        (
            "active",
            Value::Null,
            Some(ScheduleViewMismatch::ActiveWithoutGridDue),
        ),
        (
            "active",
            json!("2030-01-01T10:12:00Z"),
            Some(ScheduleViewMismatch::ActiveWithoutGridDue),
        ),
        (
            "active",
            json!("2030-01-01T10:15:00.500Z"),
            Some(ScheduleViewMismatch::ActiveWithoutGridDue),
        ),
        ("disabled", Value::Null, None),
        ("finished", Value::Null, None),
        (
            "disabled",
            on_grid.clone(),
            Some(ScheduleViewMismatch::StoppedWithDue),
        ),
        (
            "finished",
            on_grid,
            Some(ScheduleViewMismatch::StoppedWithDue),
        ),
    ];

    for (state, next_due, refusal) in cases {
        let wire = view(state, next_due);

        // Act: decoded whole, and built from its parts.
        let decoded = serde_json::from_value::<ScheduleSummaryView>(wire.clone());
        let parts: ScheduleSummaryParts = serde_json::from_value(wire.clone()).unwrap();
        let built = ScheduleSummaryView::try_from(parts);

        // Assert
        assert_eq!(built.as_ref().err(), refusal.as_ref(), "{wire}");
        assert_eq!(decoded.is_ok(), refusal.is_none(), "{wire}");
        if let Ok(view) = decoded {
            assert_eq!(serde_json::to_value(&view).unwrap(), wire);
        }
    }
}

#[test]
fn an_answer_carrying_an_active_schedule_without_its_next_due_time_is_refused() {
    // Arrange: an active schedule with no next due time, inside every answer that carries one.
    let broken = view("active", Value::Null);
    let healthy = view("active", json!("2030-01-01T10:15:00Z"));
    let answers = |schedule: &Value| {
        [
            json!({"kind": "created", "operationId": OPERATION, "schedule": schedule}),
            json!({"kind": "enabled", "operationId": OPERATION, "schedule": schedule}),
            json!({"kind": "shown", "schedule": schedule, "instruction": "summarise"}),
            json!({
                "kind": "listed", "limit": 50, "afterScheduleId": null, "schedules": [schedule],
                "nextAfterScheduleId": null,
            }),
        ]
    };

    // Act and assert: every one is refused on decode; the same answer with its due time is not.
    for answer in answers(&broken) {
        assert!(
            serde_json::from_value::<ScheduleAnswer>(answer.clone()).is_err(),
            "{answer}"
        );
    }
    for answer in answers(&healthy) {
        assert!(
            serde_json::from_value::<ScheduleAnswer>(answer.clone()).is_ok(),
            "{answer}"
        );
    }
}
