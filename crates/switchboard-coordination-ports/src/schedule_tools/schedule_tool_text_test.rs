//! Tier 1: the schedule tools' text says what a state means. A lifecycle receipt never repeats
//! the instruction; the run log names where each run ran and never claims a try that may not
//! have happened; an empty page still names how to continue; an enable past the last
//! occurrence says the schedule is finished; and an error names a next step the caller can
//! take with what it holds, never a fresh create that could make a schedule twice.
use super::super::*;
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const RUN: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn target() -> Value {
    json!({"machineId": MACHINE, "sessionId": "provider/session-1"})
}

/// A schedule's summary, as every answer but `show` carries it: no instruction.
fn schedule_view(state: &str, ownership: &str) -> Value {
    json!({
        "scheduleId": SCHEDULE, "target": target(), "threadOwnership": ownership,
        "timing": {"kind": "interval", "seconds": 900},
        "runTimeoutSeconds": 3600, "state": state,
        "creator": {"kind": "session", "session": target()},
        "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
        "nextDueAt": if state == "active" { json!("2030-01-01T10:15:00Z") } else { json!(null) },
        "endsAt": {"kind": "none"}, "updatedAt": "2030-01-01T10:00:00Z",
    })
}

fn answer_text(answer: Value) -> String {
    schedule_answer_text(&ScheduleToolResult::Returned(
        serde_json::from_value(answer).unwrap(),
    ))
}

#[test]
fn a_disabled_own_thread_schedule_says_it_still_owns_its_thread() {
    let disabled = |ownership: &str| {
        answer_text(json!({
            "kind": "disabled", "operationId": OPERATION,
            "schedule": schedule_view("disabled", ownership),
        }))
    };
    let own = disabled("ownThread");
    let shared = disabled("existingSession");
    assert!(own.contains("fires no more until enabled"), "{own}");
    assert!(own.contains("still owns its thread"), "{own}");
    assert!(!shared.contains("owns its thread"), "{shared}");
    assert!(
        !own.contains("summarise"),
        "a lifecycle receipt never repeats the instruction"
    );

    let shown = answer_text(json!({
        "kind": "shown", "schedule": schedule_view("active", "ownThread"),
        "instruction": "summarise",
    }));
    assert!(shown.contains("in its own thread"), "{shown}");
    assert!(shown.contains("never ends"), "{shown}");
    assert!(shown.contains("next run 2030-01-01T10:15:00"), "{shown}");
    assert!(shown.ends_with("Instruction:\nsummarise"), "{shown}");
}

fn run_view(state: &str, optional: &[(&str, Value)]) -> Value {
    let mut wire = json!({
        "runId": RUN, "scheduleId": SCHEDULE,
        "machineId": MACHINE, "sessionId": "provider/session-1", "state": state,
        "retryCount": 0, "dueAt": "2030-01-01T10:00:00Z",
        "startedAt": null, "finishedAt": null, "missedReason": null, "failureSummary": null,
        "updatedAt": "2030-01-01T11:00:00Z",
    });
    for (field, value) in optional {
        wire[*field] = value.clone();
    }
    wire
}

#[test]
fn the_run_log_words_each_state_and_keeps_the_instruction_to_run_show() {
    let ended = ("finishedAt", json!("2030-01-01T10:15:00Z"));
    let listed = answer_text(json!({
        "kind": "runsListed", "limit": 50, "afterRunId": null,
        "runs": [
            run_view("missed", &[ended.clone(), ("retryCount", json!(3)),
                                  ("missedReason", json!("sessionBusy"))]),
            run_view("timedOut", &[("startedAt", json!("2030-01-01T10:00:00Z")), ended.clone()]),
            run_view("retrying", &[("retryCount", json!(1))]),
        ],
        "nextAfterRunId": RUN,
    }));
    assert!(listed.contains("missed · retries used 3"), "{listed}");
    // Each row names where the run ran.
    assert_eq!(
        listed
            .matches(&format!("session provider/session-1 on machine {MACHINE}"))
            .count(),
        3,
        "{listed}"
    );
    assert!(listed.contains("the session was not stopped"), "{listed}");
    assert!(
        listed.contains("retrying at the next 5-minute mark"),
        "{listed}"
    );
    assert!(listed.contains(&format!("afterRunId {RUN}")), "{listed}");
    assert!(
        !listed.contains("summarise"),
        "a run list never repeats instructions"
    );

    let shown = answer_text(json!({
        "kind": "runShown",
        "run": run_view("failed", &[("startedAt", json!("2030-01-01T10:00:00Z")), ended,
                                    ("failureSummary", json!("the model refused"))]),
        "frozenInstruction": "summarise",
    }));
    assert!(shown.contains("failed"), "{shown}");
    assert!(
        shown.contains(&format!("session provider/session-1 on machine {MACHINE}")),
        "{shown}"
    );
    assert!(shown.contains("Failure: the model refused"), "{shown}");
    assert!(shown.ends_with("Instruction:\nsummarise"), "{shown}");
    assert_eq!(
        answer_text(json!({
            "kind": "runsListed", "limit": 50, "afterRunId": null, "runs": [],
            "nextAfterRunId": null,
        })),
        "No runs."
    );
}

#[test]
fn a_missed_run_names_its_condition_without_claiming_a_try() {
    // Arrange: a run missed at its first pickup after the retry window, with no try made.
    let ended = ("finishedAt", json!("2030-01-01T10:30:00Z"));
    let missed = |reason: &str| {
        answer_text(json!({
            "kind": "runShown",
            "run": run_view("missed", &[ended.clone(), ("missedReason", json!(reason))]),
            "frozenInstruction": "summarise",
        }))
    };

    for (reason, words) in [
        ("macOffline", "Mac offline"),
        ("sessionBusy", "session busy"),
        ("sessionBlocked", "session blocked"),
        ("sessionGone", "session gone"),
    ] {
        // Act
        let text = missed(reason);

        // Assert: the condition is named, never as a try's result or one that held at every try.
        assert!(text.contains(&format!(" · {words}\n")), "{text}");
        assert!(!text.contains("last try"), "{text}");
        assert!(!text.contains("every try"), "{text}");
    }
}

#[test]
fn an_empty_page_still_names_how_to_continue() {
    // Act: pages with nothing on them, but more after them.
    let schedules = answer_text(json!({
        "kind": "listed", "limit": 1, "afterScheduleId": null, "schedules": [],
        "nextAfterScheduleId": SCHEDULE,
    }));
    let runs = answer_text(json!({
        "kind": "runsListed", "limit": 1, "afterRunId": null, "runs": [],
        "nextAfterRunId": RUN,
    }));

    // Assert
    assert_eq!(
        schedules,
        format!("No schedules.\nMore: continue with afterScheduleId {SCHEDULE}.")
    );
    assert_eq!(
        runs,
        format!("No runs.\nMore: continue with afterRunId {RUN}.")
    );
}

#[test]
fn an_enable_past_the_last_occurrence_says_the_schedule_is_finished() {
    // Act
    let enabled = |state: &str| {
        answer_text(json!({
            "kind": "enabled", "operationId": OPERATION, "schedule": schedule_view(state, "ownThread"),
        }))
    };
    let active = enabled("active");
    let finished = enabled("finished");

    // Assert
    assert!(active.contains("next run 2030-01-01T10:15:00"), "{active}");
    assert!(finished.contains("past its last occurrence"), "{finished}");
    assert!(finished.contains("never fires again"), "{finished}");
    assert!(!finished.contains("no next run"), "{finished}");
}

/// The text a failed operation prints for an error of `class` naming `action`.
fn error_text(
    operation: &ScheduleOperation,
    class: ScheduleErrorClass,
    action: ScheduleNextAction,
) -> String {
    let error = ScheduleOperationError::about(
        operation,
        ScheduleErrorCode::OutcomeUnknown,
        ScheduleErrorStage::Link,
        class,
        action,
    )
    .unwrap();
    schedule_answer_text(&ScheduleToolResult::from(ScheduleResult::Failed(error)))
}

fn create() -> ScheduleOperation {
    serde_json::from_value(json!({
        "kind": "create", "operationId": OPERATION, "target": target(),
        "threadOwnership": "ownThread", "timing": {"kind": "interval", "seconds": 900},
        "endsAt": {"kind": "none"}, "instruction": "summarise",
    }))
    .unwrap()
}

#[test]
fn an_error_says_a_next_step_the_caller_can_take_with_what_it_holds() {
    // Arrange: a change names its schedule; a read has no operation id.
    let disable: ScheduleOperation = serde_json::from_value(
        json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}),
    )
    .unwrap();
    let run_show: ScheduleOperation =
        serde_json::from_value(json!({"kind": "runShow", "runId": RUN})).unwrap();

    // Act
    let uncertain_disable = error_text(
        &disable,
        ScheduleErrorClass::Uncertain {},
        ScheduleNextAction::RefreshThenDecide,
    );
    let unavailable_read = error_text(
        &run_show,
        ScheduleErrorClass::BrieflyUnavailable {},
        ScheduleNextAction::RetryRequest,
    );

    // Assert: a named schedule is shown; a read is simply sent again.
    assert!(
        uncertain_disable.contains(&format!("schedule_show for schedule {SCHEDULE}")),
        "{uncertain_disable}"
    );
    assert!(
        unavailable_read.ends_with("Send the same request again."),
        "{unavailable_read}"
    );
    assert!(
        !unavailable_read.contains("operationId"),
        "{unavailable_read}"
    );
}

#[test]
fn an_uncertain_create_is_never_answered_with_a_fresh_create() {
    // Act: a create whose outcome is unknown names no schedule.
    let text = error_text(
        &create(),
        ScheduleErrorClass::Uncertain {},
        ScheduleNextAction::RefreshThenDecide,
    );

    // Assert: the caller inspects the list, is warned that the list cannot prove the create,
    // and is never told to send it again under a new operationId.
    assert!(text.contains("schedule_list"), "{text}");
    assert!(!text.contains("schedule_show"), "{text}");
    assert!(
        !text.contains("decide again with a new operationId"),
        "{text}"
    );
    assert!(
        text.contains("List rows do not carry operationId"),
        "{text}"
    );
    assert!(
        text.contains(
            "do not repeat schedule_create with a new operationId unless you confirm the \
             schedule is absent"
        ),
        "{text}"
    );
    assert!(text.contains("if unsure, ask the owner"), "{text}");
}

#[test]
fn fresh_run_list_and_show_name_the_child_and_return_its_summary() {
    let run = run_view(
        "finished",
        &[
            ("startedAt", json!("2030-01-01T10:00:00Z")),
            ("finishedAt", json!("2030-01-01T10:15:00Z")),
            ("runSessionId", json!("child-1")),
            ("runSummary", json!("Ready to review")),
        ],
    );
    let page = answer_text(
        json!({"kind":"runsListed","limit":50,"runs":[run],"afterRunId":null,"nextAfterRunId":null}),
    );
    let detail =
        answer_text(json!({"kind":"runShown","run":run,"frozenInstruction":"private instruction"}));
    for text in [&page, &detail] {
        assert!(text.contains("child-1"));
        assert!(text.contains("Ready to review"));
        assert!(!text.contains("provider/session-1"));
    }
    assert!(!page.contains("private instruction"));
    assert!(detail.contains("private instruction"));
}
