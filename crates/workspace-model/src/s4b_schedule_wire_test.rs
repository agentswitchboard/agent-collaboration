//! Tier 1: the schedule wire's surgical edges. Unknown fields are refused everywhere, a
//! schedule's end is required and `none` takes no field, bounded values stay in bounds, a run
//! view never contradicts its state, an error's `whatChanged` matches its class and it repeats
//! every identity its request named, and no error echoes instruction text.
use super::{
    MissedReason, OperationId, RunTimeoutSeconds, ScheduleAnswer, ScheduleChangeExtent,
    ScheduleErrorClass, ScheduleErrorCode, ScheduleErrorStage, ScheduleFieldName,
    ScheduleLifecycleState, ScheduleNextAction, ScheduleOperation, ScheduleOperationError,
    ScheduleOperationKind, ScheduleRunStateKind, ScheduleRunSummaryView, StartFailureReason,
    ThreadOwnership,
};
use serde_json::{Value, json};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER: &str = "019f0000-0000-7000-8000-000000000002";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const HOLDER: &str = "019f0000-0000-7000-8000-000000000004";
const RUN: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn target() -> Value {
    json!({"machineId": MACHINE, "sessionId": "provider/session-1"})
}

fn create(instruction: &str) -> Value {
    json!({
        "kind": "create",
        "operationId": OPERATION,
        "target": target(),
        "threadOwnership": "ownThread",
        "timing": {"kind": "interval", "seconds": 900},
        "endsAt": {"kind": "none"},
        "instruction": instruction,
        "runTimeoutSeconds": 3600,
    })
}

fn every_operation() -> Vec<Value> {
    vec![
        create("summarise yesterday's merges"),
        json!({"kind": "list", "state": "active", "target": target(),
               "creator": {"kind": "session", "session": target()},
               "limit": 20, "afterScheduleId": SCHEDULE}),
        json!({"kind": "show", "scheduleId": SCHEDULE}),
        json!({"kind": "updateInstruction", "operationId": OPERATION, "scheduleId": SCHEDULE,
               "instruction": "new text"}),
        json!({"kind": "updateTimeout", "operationId": OPERATION, "scheduleId": SCHEDULE,
               "runTimeoutSeconds": 600}),
        json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}),
        json!({"kind": "enable", "operationId": OPERATION, "scheduleId": SCHEDULE}),
        json!({"kind": "runsList", "scheduleId": SCHEDULE, "state": "missed", "limit": 10,
               "afterRunId": RUN}),
        json!({"kind": "runShow", "runId": RUN}),
    ]
}

fn operation(wire: Value) -> ScheduleOperation {
    serde_json::from_value(wire).unwrap_or_else(|error| panic!("fixture: {error:?}"))
}

#[test]
fn every_operation_round_trips_and_refuses_unknown_fields() {
    let mut kinds = Vec::new();
    for wire in every_operation() {
        let parsed = operation(wire.clone());
        assert_eq!(serde_json::to_value(&parsed).unwrap(), wire);
        kinds.push(parsed.kind());
        let mut extra = wire;
        let _previous = extra
            .as_object_mut()
            .unwrap()
            .insert("markRan".into(), json!(true));
        assert!(serde_json::from_value::<ScheduleOperation>(extra).is_err());
    }
    kinds.dedup();
    assert_eq!(kinds.len(), 9, "each wire form is a distinct operation");
}

#[test]
fn a_schedule_end_is_required_and_none_takes_no_field() {
    let mut without_end = create("x");
    without_end.as_object_mut().unwrap().remove("endsAt");
    let mut none_with_extra = create("x");
    let _previous = none_with_extra
        .as_object_mut()
        .unwrap()
        .insert("endsAt".into(), json!({"kind": "none", "extra": 1}));
    let mut at_end = create("x");
    let _previous = at_end.as_object_mut().unwrap().insert(
        "endsAt".into(),
        json!({"kind": "at", "at": "2030-01-01T10:00:00Z"}),
    );
    let mut at_with_extra = at_end.clone();
    let _previous = at_with_extra
        .get_mut("endsAt")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("extra".into(), json!(1));

    assert!(serde_json::from_value::<ScheduleOperation>(without_end).is_err());
    assert!(serde_json::from_value::<ScheduleOperation>(none_with_extra).is_err());
    assert!(serde_json::from_value::<ScheduleOperation>(at_with_extra).is_err());
    assert!(serde_json::from_value::<ScheduleOperation>(at_end).is_ok());
    assert!(
        serde_json::from_value::<super::ScheduleEnd>(json!({"kind": "none", "extra": 1})).is_err()
    );
}

#[test]
fn bounded_values_refuse_what_lies_outside_their_bounds_and_defaults_hold() {
    let mut without_timeout = create("x");
    without_timeout
        .as_object_mut()
        .unwrap()
        .remove("runTimeoutSeconds");
    let ScheduleOperation::Create {
        run_timeout_seconds,
        ..
    } = operation(without_timeout)
    else {
        panic!("a create decodes as one");
    };
    assert_eq!(run_timeout_seconds, RunTimeoutSeconds::DEFAULT);
    assert_eq!(RunTimeoutSeconds::DEFAULT.seconds(), 3_600);
    for (field, value) in [
        ("runTimeoutSeconds", json!(0)),
        ("runTimeoutSeconds", json!(604_801)),
        ("operationId", json!("00000000-0000-4000-8000-000000000001")),
        ("instruction", json!("")),
    ] {
        let mut bad = create("x");
        bad[field] = value.clone();
        assert!(
            serde_json::from_value::<ScheduleOperation>(bad).is_err(),
            "{field} = {value}"
        );
    }
    assert!(
        serde_json::from_value::<ScheduleOperation>(json!({"kind": "list", "limit": 101})).is_err()
    );
    assert!(serde_json::from_value::<super::StartAttempt>(json!(4)).is_err());
    assert!(super::RunFailureSummary::new("bell\u{7}".to_owned()).is_err());
    assert!(super::RunFailureSummary::new("line\nnext\ttab".to_owned()).is_ok());
}

/// A run view on the wire, in `state`, with the optional fields given.
pub(super) fn run_view(state: &str, optional: &[(&str, Value)]) -> Value {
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
fn a_run_view_decodes_only_when_its_fields_agree_with_its_state() {
    let started = ("startedAt", json!("2030-01-01T10:01:00Z"));
    let ended = ("finishedAt", json!("2030-01-01T10:30:00Z"));
    let missed = ("missedReason", json!("sessionBusy"));
    let failure = ("failureSummary", json!("the model refused"));
    let consistent = [
        run_view("due", &[]),
        run_view("retrying", &[("retryCount", json!(2))]),
        run_view("running", std::slice::from_ref(&started)),
        run_view("finished", &[started.clone(), ended.clone()]),
        run_view("timedOut", &[started.clone(), ended.clone()]),
        run_view("failed", &[started.clone(), ended.clone(), failure.clone()]),
        run_view("missed", &[ended.clone(), missed.clone()]),
        run_view("startUnconfirmed", std::slice::from_ref(&ended)),
    ];
    for wire in consistent {
        let view: ScheduleRunSummaryView = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&view).unwrap(), wire);
    }
    let contradictory = [
        run_view("missed", std::slice::from_ref(&ended)),
        run_view("running", &[started.clone(), missed.clone()]),
        run_view(
            "finished",
            &[started.clone(), ended.clone(), failure.clone()],
        ),
        run_view("failed", &[started.clone(), ended.clone()]),
        run_view("running", &[]),
        run_view("finished", std::slice::from_ref(&started)),
        run_view("missed", &[started.clone(), ended.clone(), missed.clone()]),
        run_view("due", &[("retryCount", json!(1))]),
        run_view("running", &[("startedAt", json!("2030-01-01T09:59:00Z"))]),
        run_view(
            "finished",
            &[
                started.clone(),
                ("finishedAt", json!("2030-01-01T10:00:30Z")),
            ],
        ),
        run_view(
            "finished",
            &[started, ended, ("updatedAt", json!("2030-01-01T10:10:00Z"))],
        ),
        // A retrying run waits for a retry, 1 to 3; the try at the mark is 0.
        run_view("retrying", &[("retryCount", json!(0))]),
        // Every run is recorded for a mark on the UTC five-minute grid.
        run_view("due", &[("dueAt", json!("2030-01-01T10:02:00Z"))]),
        run_view(
            "missed",
            &[
                ("dueAt", json!("2030-01-01T10:00:01Z")),
                ("finishedAt", json!("2030-01-01T10:30:00Z")),
                missed,
            ],
        ),
    ];
    for wire in contradictory {
        assert!(
            serde_json::from_value::<ScheduleRunSummaryView>(wire.clone()).is_err(),
            "{wire}"
        );
    }
    let mut extra = run_view("due", &[]);
    let _previous = extra
        .as_object_mut()
        .unwrap()
        .insert("deliveredAt".into(), json!("2030-01-01T10:00:00Z"));
    assert!(serde_json::from_value::<ScheduleRunSummaryView>(extra).is_err());
}

pub(super) fn error_wire(class: Value, what_changed: &str, next_action: &str) -> Value {
    json!({
        "code": "centralUnavailable", "stage": "link", "class": class,
        "scheduleId": SCHEDULE, "runId": null, "operationId": OPERATION,
        "whatChanged": what_changed, "nextAction": next_action,
    })
}

#[test]
fn an_error_whose_what_changed_contradicts_its_class_is_refused() {
    // Every class, each with a next action it allows, beside every extent.
    let classes = [
        (
            json!({"kind": "invalidRequest", "field": "timing.at"}),
            "fixRequest",
        ),
        (json!({"kind": "notFound"}), "refreshThenDecide"),
        (json!({"kind": "notPermitted"}), "askOwner"),
        (
            json!({"kind": "preconditionFailed", "currentState": "finished", "requiredState": "disabled"}),
            "refreshThenDecide",
        ),
        (json!({"kind": "operationConflict"}), "chooseAnotherThread"),
        (json!({"kind": "brieflyUnavailable"}), "retrySameOperation"),
        (json!({"kind": "partlyApplied"}), "refreshThenDecide"),
        (json!({"kind": "uncertain"}), "refreshThenDecide"),
    ];
    for (class, next_action) in classes {
        let expected: ScheduleErrorClass = serde_json::from_value(class.clone()).unwrap();
        for extent in [
            ScheduleChangeExtent::Nothing,
            ScheduleChangeExtent::SomeApplied,
            ScheduleChangeExtent::Unknown,
        ] {
            let word = serde_json::to_value(extent).unwrap();
            let decoded = serde_json::from_value::<ScheduleOperationError>(error_wire(
                class.clone(),
                word.as_str().unwrap(),
                next_action,
            ));
            assert_eq!(
                decoded.is_ok(),
                expected.what_changed() == extent,
                "{class} with {word}"
            );
        }
    }
    assert!(
        serde_json::from_value::<ScheduleErrorClass>(json!({"kind": "notFound", "x": 1})).is_err()
    );
}

/// A passing outage: a write is resent with its operation id, a read is simply sent again.
fn unavailable(about: &ScheduleOperation) -> ScheduleOperationError {
    let retry = if about.is_write() {
        ScheduleNextAction::RetrySameOperation
    } else {
        ScheduleNextAction::RetryRequest
    };
    ScheduleOperationError::about(
        about,
        ScheduleErrorCode::CentralUnavailable,
        ScheduleErrorStage::Link,
        ScheduleErrorClass::BrieflyUnavailable {},
        retry,
    )
    .unwrap_or_else(|error| panic!("fixture: {error:?}"))
}

#[test]
fn an_error_repeats_every_identity_its_request_named() {
    let disable =
        operation(json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}));
    let run_show = operation(json!({"kind": "runShow", "runId": RUN}));
    let create_op = operation(create("x"));
    assert!(unavailable(&disable).concerns(&disable.subject()));
    assert!(unavailable(&run_show).concerns(&run_show.subject()));

    let mut without_schedule = unavailable(&disable);
    without_schedule.schedule_id = None;
    assert!(!without_schedule.concerns(&disable.subject()));
    let mut without_run = unavailable(&run_show);
    without_run.run_id = None;
    assert!(!without_run.concerns(&run_show.subject()));
    let mut other_operation = unavailable(&disable);
    other_operation.operation_id = Some(OperationId::try_from(OTHER.to_owned()).unwrap());
    assert!(!other_operation.concerns(&disable.subject()));

    // A refused create names the schedule that holds the own thread.
    let mut thread_held = ScheduleOperationError::about(
        &create_op,
        ScheduleErrorCode::ThreadOwnedByAnotherSchedule,
        ScheduleErrorStage::Admission,
        ScheduleErrorClass::OperationConflict {},
        ScheduleNextAction::ChooseAnotherThread,
    )
    .unwrap();
    thread_held.schedule_id = Some(HOLDER.to_owned().try_into().unwrap());
    assert!(thread_held.concerns(&create_op.subject()));
    assert!(thread_held.to_string().contains(HOLDER));
}

#[test]
fn an_error_never_echoes_instruction_text() {
    let secret = format!("sk-live-{}", "PRIVATE-INSTRUCTION-".repeat(300));
    let create_op = operation(create(&secret));
    assert!(serde_json::from_value::<ScheduleFieldName>(json!(secret)).is_err());
    let error = ScheduleOperationError::about(
        &create_op,
        ScheduleErrorCode::InvalidTiming,
        ScheduleErrorStage::Admission,
        ScheduleErrorClass::InvalidRequest {
            field: ScheduleFieldName::TimingSeconds,
        },
        ScheduleNextAction::FixRequest,
    )
    .unwrap();
    for rendering in [
        error.to_string(),
        format!("{error:?}"),
        serde_json::to_string(&error).unwrap(),
    ] {
        assert!(!rendering.contains("PRIVATE-INSTRUCTION"), "{rendering}");
        assert!(!rendering.contains("sk-live"), "{rendering}");
    }
}

#[test]
fn an_answer_fits_only_the_request_it_answers() {
    let disable =
        operation(json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}));
    let runs = operation(json!({"kind": "runsList", "scheduleId": SCHEDULE}));
    let schedule_view = |id: &str| {
        json!({
            "scheduleId": id, "target": target(), "threadOwnership": "ownThread",
            "timing": {"kind": "interval", "seconds": 900},
            "runTimeoutSeconds": 3600, "state": "disabled",
            "creator": {"kind": "session", "session": target()},
            "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
            "nextDueAt": null, "endsAt": {"kind": "none"}, "updatedAt": "2030-01-01T10:00:00Z",
        })
    };
    let answer = |kind: &str, id: &str| -> ScheduleAnswer {
        serde_json::from_value(
            json!({"kind": kind, "operationId": OPERATION, "schedule": schedule_view(id)}),
        )
        .unwrap()
    };
    assert!(answer("disabled", SCHEDULE).answers(&disable.subject()));
    assert!(!answer("disabled", HOLDER).answers(&disable.subject()));
    assert!(!answer("enabled", SCHEDULE).answers(&disable.subject()));

    let mut other_run = run_view("due", &[]);
    let _previous = other_run
        .as_object_mut()
        .unwrap()
        .insert("scheduleId".into(), json!(HOLDER));
    let listed = |run: Value| -> ScheduleAnswer {
        serde_json::from_value(json!({
            "kind": "runsListed", "limit": 50, "afterRunId": null, "runs": [run],
            "nextAfterRunId": null,
        }))
        .unwrap()
    };
    assert!(listed(run_view("due", &[])).answers(&runs.subject()));
    assert!(!listed(other_run).answers(&runs.subject()));
}

// Exhaustive, wildcard-free word tables: a new variant stops this test compiling until its
// wire word (and the tools' wording) is decided.
fn run_state_word(state: ScheduleRunStateKind) -> &'static str {
    match state {
        ScheduleRunStateKind::Due => "due",
        ScheduleRunStateKind::Starting => "starting",
        ScheduleRunStateKind::Retrying => "retrying",
        ScheduleRunStateKind::Running => "running",
        ScheduleRunStateKind::Finished => "finished",
        ScheduleRunStateKind::TimedOut => "timedOut",
        ScheduleRunStateKind::Failed => "failed",
        ScheduleRunStateKind::Missed => "missed",
        ScheduleRunStateKind::StartUnconfirmed => "startUnconfirmed",
    }
}

fn missed_word(reason: MissedReason) -> &'static str {
    match reason {
        MissedReason::CentralBusy => "centralBusy",
        MissedReason::MacOffline => "macOffline",
        MissedReason::SessionBusy => "sessionBusy",
        MissedReason::InternalFault => "internalFault",
        MissedReason::SessionBlocked => "sessionBlocked",
        MissedReason::SessionClosed => "sessionClosed",
        MissedReason::SessionGone => "sessionGone",
        MissedReason::PreviousRunStillRunning => "previousRunStillRunning",
        MissedReason::RetryWindowExpired => "retryWindowExpired",
    }
}

fn start_failure_word(reason: StartFailureReason) -> &'static str {
    match reason {
        StartFailureReason::MacOffline => "macOffline",
        StartFailureReason::SessionBusy => "sessionBusy",
        StartFailureReason::InternalFault => "internalFault",
        StartFailureReason::SessionBlocked => "sessionBlocked",
        StartFailureReason::SessionGone => "sessionGone",
    }
}

fn lifecycle_word(state: ScheduleLifecycleState) -> &'static str {
    match state {
        ScheduleLifecycleState::Active => "active",
        ScheduleLifecycleState::Disabled => "disabled",
        ScheduleLifecycleState::Finished => "finished",
    }
}

fn ownership_word(ownership: ThreadOwnership) -> &'static str {
    match ownership {
        ThreadOwnership::OwnThread => "ownThread",
        ThreadOwnership::ExistingSession => "existingSession",
    }
}

#[test]
fn every_closed_word_matches_the_schedules_page() {
    let words = |value: Value, expected: &str| assert_eq!(value, json!(expected));
    for state in [
        ScheduleRunStateKind::Due,
        ScheduleRunStateKind::Starting,
        ScheduleRunStateKind::Retrying,
        ScheduleRunStateKind::Running,
        ScheduleRunStateKind::Finished,
        ScheduleRunStateKind::TimedOut,
        ScheduleRunStateKind::Failed,
        ScheduleRunStateKind::Missed,
        ScheduleRunStateKind::StartUnconfirmed,
    ] {
        words(serde_json::to_value(state).unwrap(), run_state_word(state));
    }
    for reason in [
        MissedReason::CentralBusy,
        MissedReason::MacOffline,
        MissedReason::SessionBusy,
        MissedReason::InternalFault,
        MissedReason::SessionBlocked,
        MissedReason::SessionClosed,
        MissedReason::SessionGone,
        MissedReason::PreviousRunStillRunning,
        MissedReason::RetryWindowExpired,
    ] {
        words(serde_json::to_value(reason).unwrap(), missed_word(reason));
    }
    for reason in [
        StartFailureReason::MacOffline,
        StartFailureReason::SessionBusy,
        StartFailureReason::InternalFault,
        StartFailureReason::SessionBlocked,
        StartFailureReason::SessionGone,
    ] {
        words(
            serde_json::to_value(reason).unwrap(),
            start_failure_word(reason),
        );
    }
    for state in [
        ScheduleLifecycleState::Active,
        ScheduleLifecycleState::Disabled,
        ScheduleLifecycleState::Finished,
    ] {
        words(serde_json::to_value(state).unwrap(), lifecycle_word(state));
    }
    for ownership in [ThreadOwnership::OwnThread, ThreadOwnership::ExistingSession] {
        words(
            serde_json::to_value(ownership).unwrap(),
            ownership_word(ownership),
        );
    }
}

#[test]
fn the_create_schema_requires_the_end_states_the_grid_and_closes_every_object() {
    let schema = serde_json::to_value(schemars::schema_for!(ScheduleOperation)).unwrap();
    let text = schema.to_string();
    assert!(text.contains("\"x-gridSeconds\":300"));
    let create_variant = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["properties"]["kind"]["const"] == json!("create"))
        .unwrap();
    let required: Vec<&str> = create_variant["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert!(required.contains(&"endsAt"));
    assert!(!required.contains(&"runTimeoutSeconds"));
    assert_eq!(create_variant["additionalProperties"], json!(false));
    assert_eq!(
        operation(create("x")).subject().kind,
        ScheduleOperationKind::Create
    );
}
