//! Tier 1: a schedule page is taken only when it keeps ascending id order, and a run log page
//! only when it keeps descending (newest first) id order, from the cursor it came from with a
//! continuation that never leads back; and a schedule view has a next due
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

/// Schedule pages with A < B < C. A page keeps ascending id order above its cursor; its
/// continuation is at or above its last item, or on an empty page above its cursor. So a page
/// never repeats or rewinds, and no chain of empty pages loops back (after A to B, then after B
/// back to A).
const ASCENDING: [PageCase; 16] = [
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

/// Run log pages, newest first, with A < B < C (C newest). A page keeps descending id order
/// below its cursor; its continuation is its last item or older, or on an empty page older
/// than its cursor. So a page never repeats or rewinds, an oldest-first page is refused, and
/// no chain of empty pages loops back (after C to B, then after B back to C).
const DESCENDING: [PageCase; 17] = [
    page_case(Some(C), &[B], Some(C), false),
    page_case(Some(C), &[], Some(C), false),
    page_case(Some(B), &[], Some(B), false),
    page_case(Some(C), &[B, A], Some(B), false),
    page_case(Some(C), &[B], Some(B), true),
    page_case(Some(C), &[B, A], Some(A), true),
    page_case(Some(C), &[], Some(B), true),
    page_case(Some(B), &[], Some(C), false),
    page_case(Some(C), &[B], None, true),
    page_case(Some(B), &[B], None, false),
    page_case(Some(B), &[C], None, false),
    page_case(Some(C), &[A, B], None, false),
    page_case(Some(C), &[B, B], None, false),
    page_case(None, &[A, B], None, false),
    page_case(None, &[C, B], Some(C), false),
    page_case(None, &[C, B], Some(B), true),
    page_case(None, &[C, B], Some(A), true),
];

#[test]
fn a_schedule_page_is_taken_only_when_it_keeps_ascending_order() {
    // Arrange
    let schedule = |id: &str| summary(id, "provider/a", "active", "provider/c");

    for PageCase {
        after,
        items,
        next,
        taken,
    } in ASCENDING
    {
        let request =
            operation(json!({"kind": "list", "limit": 3, "afterScheduleId": after})).subject();

        // Act
        let page: ScheduleAnswer = serde_json::from_value(json!({
            "kind": "listed", "limit": 3, "afterScheduleId": after,
            "schedules": items.iter().map(|id| schedule(id)).collect::<Vec<_>>(),
            "nextAfterScheduleId": next,
        }))
        .unwrap();

        // Assert
        assert_eq!(
            page.answers(&request),
            taken,
            "after {after:?}: {items:?} then {next:?}"
        );
    }
}

#[test]
fn a_run_page_is_taken_only_when_it_keeps_descending_order() {
    // Arrange
    let run = |id: &str| {
        let mut view = run_view("due", &[]);
        view["runId"] = json!(id);
        view
    };

    for PageCase {
        after,
        items,
        next,
        taken,
    } in DESCENDING
    {
        let request =
            operation(json!({"kind": "runsList", "limit": 3, "afterRunId": after})).subject();

        // Act
        let page: ScheduleAnswer = serde_json::from_value(json!({
            "kind": "runsListed", "limit": 3, "afterRunId": after,
            "runs": items.iter().map(|id| run(id)).collect::<Vec<_>>(), "nextAfterRunId": next,
        }))
        .unwrap();

        // Assert
        assert_eq!(
            page.answers(&request),
            taken,
            "after {after:?}: {items:?} then {next:?}"
        );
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
