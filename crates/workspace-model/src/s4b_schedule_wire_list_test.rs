//! Tier 1: a list page is taken only when every item lies inside the filters its request named,
//! a list never carries instruction text, an error names a next action its class allows, and an
//! invalid field is named only from the closed list.
use super::tests::{error_wire, run_view};
use super::{
    ScheduleAnswer, ScheduleErrorClass, ScheduleErrorCode, ScheduleErrorStage, ScheduleFieldName,
    ScheduleNextAction, ScheduleOperation, ScheduleOperationError, ScheduleRunSummaryView,
    ScheduleSummaryView,
};
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const HOLDER: &str = "019f0000-0000-7000-8000-000000000004";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";
const SECRET_TEXT: &str = "PRIVATE-INSTRUCTION-summarise-merges";

fn session(name: &str) -> Value {
    json!({"machineId": MACHINE, "sessionId": name})
}

/// A schedule as a list carries it, without its instruction.
fn summary(id: &str, target: &str, state: &str, creator: &str) -> Value {
    json!({
        "scheduleId": id, "target": session(target), "threadOwnership": "ownThread",
        "timing": {"kind": "interval", "seconds": 900},
        "runTimeoutSeconds": 3600, "state": state,
        "creator": {"kind": "session", "session": session(creator)},
        "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
        "nextDueAt": null, "endsAt": {"kind": "none"}, "updatedAt": "2030-01-01T10:00:00Z",
    })
}

fn operation(wire: Value) -> ScheduleOperation {
    serde_json::from_value(wire).unwrap()
}

fn listed(schedules: Vec<Value>) -> ScheduleAnswer {
    serde_json::from_value(
        json!({"kind": "listed", "schedules": schedules, "nextAfterScheduleId": null}),
    )
    .unwrap()
}

#[test]
fn a_schedule_page_is_taken_only_when_every_schedule_lies_inside_its_filters() {
    // Arrange: a list of A's disabled schedules made by session C.
    let filtered = operation(json!({
        "kind": "list", "state": "disabled", "target": session("provider/a"),
        "creator": {"kind": "session", "session": session("provider/c")},
    }));
    let unfiltered = operation(json!({"kind": "list"}));
    let fits = summary(SCHEDULE, "provider/a", "disabled", "provider/c");
    let mismatches = [
        summary(HOLDER, "provider/a", "active", "provider/c"),
        summary(HOLDER, "provider/b", "disabled", "provider/c"),
        summary(HOLDER, "provider/a", "disabled", "provider/d"),
    ];

    // Act and assert: one item off any filter refuses the whole page.
    assert!(listed(vec![fits.clone()]).answers(&filtered.subject()));
    for mismatch in mismatches {
        assert!(
            !listed(vec![fits.clone(), mismatch.clone()]).answers(&filtered.subject()),
            "{mismatch}"
        );
        assert!(listed(vec![mismatch]).answers(&unfiltered.subject()));
    }
    let mut no_filter = filtered.subject();
    no_filter.list_filter = None;
    assert!(
        !listed(vec![]).answers(&no_filter),
        "a list subject names its filters"
    );
}

fn runs_listed(runs: Vec<Value>) -> ScheduleAnswer {
    serde_json::from_value(json!({"kind": "runsListed", "runs": runs, "nextAfterRunId": null}))
        .unwrap()
}

#[test]
fn a_run_page_is_taken_only_when_every_run_lies_inside_its_filters() {
    // Arrange: the failed runs of one schedule.
    let filtered =
        operation(json!({"kind": "runsList", "scheduleId": SCHEDULE, "state": "failed"}));
    let failed = run_view(
        "failed",
        &[
            ("startedAt", json!("2030-01-01T10:01:00Z")),
            ("finishedAt", json!("2030-01-01T10:30:00Z")),
            ("failureSummary", json!("the model refused")),
        ],
    );
    let finished = run_view(
        "finished",
        &[
            ("startedAt", json!("2030-01-01T10:01:00Z")),
            ("finishedAt", json!("2030-01-01T10:30:00Z")),
        ],
    );
    let mut other_schedule = failed.clone();
    other_schedule["scheduleId"] = json!(HOLDER);

    // Act and assert
    assert!(runs_listed(vec![failed.clone()]).answers(&filtered.subject()));
    assert!(!runs_listed(vec![failed.clone(), finished]).answers(&filtered.subject()));
    assert!(!runs_listed(vec![failed, other_schedule]).answers(&filtered.subject()));
}

#[test]
fn a_list_never_carries_instruction_text_and_only_show_does() {
    // Arrange
    let mut with_text = summary(SCHEDULE, "provider/a", "active", "provider/c");
    with_text["instruction"] = json!(SECRET_TEXT);
    let mut run_with_text = run_view("due", &[]);
    run_with_text["frozenInstruction"] = json!(SECRET_TEXT);
    let shown = json!({
        "kind": "shown",
        "schedule": summary(SCHEDULE, "provider/a", "active", "provider/c"),
        "instruction": SECRET_TEXT,
    });
    let run_shown = json!({
        "kind": "runShown", "run": run_view("due", &[]), "frozenInstruction": SECRET_TEXT,
    });

    // Act
    let schedule_page = serde_json::from_value::<ScheduleAnswer>(
        json!({"kind": "listed", "schedules": [with_text], "nextAfterScheduleId": null}),
    );
    let run_page = serde_json::from_value::<ScheduleAnswer>(
        json!({"kind": "runsListed", "runs": [run_with_text], "nextAfterRunId": null}),
    );
    let clean_pages = [
        listed(vec![summary(
            SCHEDULE,
            "provider/a",
            "active",
            "provider/c",
        )]),
        runs_listed(vec![run_view("due", &[])]),
    ];

    // Assert: a page with instruction text is refused; show and runShow carry it.
    assert!(
        schedule_page.is_err(),
        "a listed schedule has no instruction"
    );
    assert!(run_page.is_err(), "a listed run has no frozen instruction");
    for page in clean_pages {
        let encoded = serde_json::to_string(&page).unwrap();
        assert!(!encoded.contains("nstruction"), "{encoded}");
    }
    for schema in [
        serde_json::to_value(schemars::schema_for!(ScheduleSummaryView)).unwrap(),
        serde_json::to_value(schemars::schema_for!(ScheduleRunSummaryView)).unwrap(),
    ] {
        let properties = schema["properties"].as_object().unwrap();
        assert!(
            properties.keys().all(|name| !name.contains("nstruction")),
            "{properties:?}"
        );
    }
    for answer in [shown, run_shown] {
        let decoded: ScheduleAnswer = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), answer);
    }
}

const ALL_CLASSES: [&str; 8] = [
    "invalidRequest",
    "notFound",
    "notPermitted",
    "preconditionFailed",
    "operationConflict",
    "brieflyUnavailable",
    "partlyApplied",
    "uncertain",
];

const ALL_NEXT_ACTIONS: [ScheduleNextAction; 6] = [
    ScheduleNextAction::FixRequest,
    ScheduleNextAction::RefreshThenDecide,
    ScheduleNextAction::RetrySameOperation,
    ScheduleNextAction::ChooseAnotherThread,
    ScheduleNextAction::AskOwner,
    ScheduleNextAction::NoneNeeded,
];

fn class_wire(kind: &str) -> Value {
    match kind {
        "invalidRequest" => json!({"kind": kind, "field": "timing.at"}),
        "preconditionFailed" => {
            json!({"kind": kind, "currentState": "finished", "requiredState": "disabled"})
        }
        _ => json!({"kind": kind}),
    }
}

/// The steps each class allows, restated from the schedules page: fix a field, show and decide
/// again, ask the owner, choose another thread, retry a passing outage as is; an operation
/// whose outcome is partly saved or unknown is shown before anything else.
fn stated_next_actions(class: &str) -> &'static [ScheduleNextAction] {
    use ScheduleNextAction as Next;
    match class {
        "invalidRequest" => &[Next::FixRequest],
        "notFound" => &[Next::FixRequest, Next::RefreshThenDecide],
        "notPermitted" => &[Next::AskOwner],
        "preconditionFailed" => &[Next::RefreshThenDecide, Next::NoneNeeded],
        "operationConflict" => &[Next::ChooseAnotherThread, Next::RefreshThenDecide],
        "brieflyUnavailable" => &[Next::RetrySameOperation],
        _ => &[Next::RefreshThenDecide],
    }
}

#[test]
fn an_error_decodes_and_builds_only_with_a_next_action_its_class_allows() {
    // Arrange
    let disable =
        operation(json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}));
    let mut allowed_pairs = 0;

    for class in ALL_CLASSES {
        let decoded_class: ScheduleErrorClass = serde_json::from_value(class_wire(class)).unwrap();
        let extent = serde_json::to_value(decoded_class.what_changed()).unwrap();
        for action in ALL_NEXT_ACTIONS {
            let word = serde_json::to_value(action).unwrap();

            // Act
            let decoded = serde_json::from_value::<ScheduleOperationError>(error_wire(
                class_wire(class),
                extent.as_str().unwrap(),
                word.as_str().unwrap(),
            ));
            let built = ScheduleOperationError::about(
                &disable,
                ScheduleErrorCode::OutcomeUnknown,
                ScheduleErrorStage::Link,
                decoded_class.clone(),
                action,
            );

            // Assert: decoding, building and the class agree with the stated table.
            let stated = stated_next_actions(class).contains(&action);
            assert_eq!(decoded.is_ok(), stated, "{class} with {word}");
            assert_eq!(built.is_ok(), stated, "{class} with {word}");
            assert_eq!(decoded_class.allows_next_action(action), stated);
            allowed_pairs += usize::from(stated);
        }
    }
    assert_eq!(allowed_pairs, 11);
    for blind in [
        ScheduleNextAction::RetrySameOperation,
        ScheduleNextAction::NoneNeeded,
    ] {
        assert!(!ScheduleErrorClass::Uncertain {}.allows_next_action(blind));
    }
}

#[test]
fn an_invalid_field_is_named_only_from_the_closed_list() {
    // Arrange: a known field, and short tokens shaped like field names.
    let known = json!({"kind": "invalidRequest", "field": "endsAt.at"});

    // Act and assert
    assert_eq!(
        serde_json::from_value::<ScheduleErrorClass>(known).unwrap(),
        ScheduleErrorClass::InvalidRequest {
            field: ScheduleFieldName::EndsAtAt,
        }
    );
    for token in ["hunter2", "ghpAbc123", "summarise.merges"] {
        assert!(
            serde_json::from_value::<ScheduleErrorClass>(
                json!({"kind": "invalidRequest", "field": token})
            )
            .is_err(),
            "{token} is no schedule field"
        );
    }
    assert_eq!(ScheduleFieldName::AfterRunId.as_str(), "afterRunId");
}
