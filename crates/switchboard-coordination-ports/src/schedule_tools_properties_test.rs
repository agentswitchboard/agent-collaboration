//! Tier 2: properties of the schedule wire the tools carry, over generated inputs. Every
//! operation, built as a Rust value, decodes back to exactly that value inside a command; an
//! error made for an operation concerns it and stops concerning it once it drops an identity
//! the request named or names another operation; a lifecycle answer answers only its own
//! operation and schedule, in a state its change can leave; an error decodes only when
//! `whatChanged` is the extent its class states and `nextAction` a step its class allows, in a
//! form the request can be resent; a schedule view decodes and builds exactly when it has a
//! next due time on the grid if and only if it is active; and a run view, listed or shown,
//! decodes exactly when its fields and try count agree with its state, its mark is on the grid
//! and its times are in order. Each oracle is restated here from the schedules page rather
//! than read from the code under test.
use hegel::generators as gs;
use serde_json::{Value, json};

use super::{
    ScheduleAnswer, ScheduleErrorClass, ScheduleErrorCode, ScheduleErrorStage, ScheduleNextAction,
    ScheduleOperation, ScheduleOperationError, ScheduleRunSummaryView,
};
use workspace_ids::AutomationId;
use workspace_model::automation_timing::TimingRule;
use workspace_model::s4b_schedule_wire::{
    OperationId, RunTimeoutSeconds, ScheduleCommand, ScheduleEnd, ScheduleLifecycleState,
    SchedulePageLimit, ScheduleSummaryParts, ScheduleSummaryView, ThreadOwnership,
};

const OTHER_OPERATION: &str = "019f0000-0000-7000-8000-ffffffffffff";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

/// A UUIDv7 with a drawn tail; never [`OTHER_OPERATION`].
fn draw_id(case: &hegel::TestCase) -> String {
    let tail = case.draw(
        gs::integers::<u64>()
            .min_value(0)
            .max_value(0xffff_ffff_fffe),
    );
    format!("019f0000-0000-7000-8000-{tail:012x}")
}

fn draw_index(case: &hegel::TestCase, last: usize) -> usize {
    case.draw(gs::integers::<usize>().min_value(0).max_value(last))
}

fn target() -> Value {
    json!({"machineId": MACHINE, "sessionId": "provider/session-1"})
}

const LIFECYCLE: [&str; 3] = ["active", "disabled", "finished"];
const LIFECYCLE_STATES: [ScheduleLifecycleState; 3] = [
    ScheduleLifecycleState::Active,
    ScheduleLifecycleState::Disabled,
    ScheduleLifecycleState::Finished,
];
const RUN_STATES: [&str; 9] = [
    "due",
    "starting",
    "retrying",
    "running",
    "finished",
    "timedOut",
    "failed",
    "missed",
    "startUnconfirmed",
];

/// One value of a leaf type (an id, a session, a text) read from its wire form.
fn leaf<Leaf: serde::de::DeserializeOwned>(wire: Value) -> Leaf {
    serde_json::from_value(wire).unwrap()
}

fn draw_some<Item>(case: &hegel::TestCase, item: impl FnOnce() -> Item) -> Option<Item> {
    case.draw(gs::booleans()).then(item)
}

fn draw_timeout(case: &hegel::TestCase) -> RunTimeoutSeconds {
    RunTimeoutSeconds::new(case.draw(gs::integers::<u32>().min_value(1).max_value(604_800)))
        .unwrap()
}

/// One of the nine operations, built as the Rust value, with drawn identities and bounded
/// values.
fn draw_operation(case: &hegel::TestCase) -> ScheduleOperation {
    let operation_id: OperationId = leaf(json!(draw_id(case)));
    let schedule_id: AutomationId = leaf(json!(draw_id(case)));
    let limit =
        SchedulePageLimit::new(case.draw(gs::integers::<u16>().min_value(1).max_value(100)))
            .unwrap();
    match draw_index(case, 8) {
        0 => ScheduleOperation::Create {
            instruction_template_id: None,
            instruction_revision: None,
            catch_up_on_reconnect: false,
            run_session_mode: None,
            fresh_launch: None,
            operation_id,
            target: leaf(target()),
            thread_ownership: if case.draw(gs::booleans()) {
                ThreadOwnership::OwnThread
            } else {
                ThreadOwnership::ExistingSession
            },
            timing: TimingRule::Interval {
                seconds: 300 * case.draw(gs::integers::<u32>().min_value(1).max_value(288)),
            },
            ends_at: if case.draw(gs::booleans()) {
                ScheduleEnd::None {}
            } else {
                ScheduleEnd::At {
                    at: leaf(json!("2030-02-01T00:00:00Z")),
                }
            },
            instruction: leaf(json!(format!("instruction {}", draw_index(case, 9_999)))),
            run_timeout_seconds: draw_timeout(case),
        },
        1 => ScheduleOperation::List {
            state: draw_some(case, || LIFECYCLE_STATES[draw_index(case, 2)]),
            target: draw_some(case, || leaf(target())),
            creator: draw_some(case, || {
                leaf(json!({"kind": "session", "session": target()}))
            }),
            limit,
            after_schedule_id: draw_some(case, || schedule_id),
        },
        2 => ScheduleOperation::Show { schedule_id },
        3 => ScheduleOperation::UpdateInstruction {
            instruction_template_id: None,
            instruction_revision: None,
            operation_id,
            schedule_id,
            instruction: leaf(json!("later text")),
        },
        4 => ScheduleOperation::UpdateTimeout {
            operation_id,
            schedule_id,
            run_timeout_seconds: draw_timeout(case),
        },
        5 => ScheduleOperation::Disable {
            operation_id,
            schedule_id,
        },
        6 => ScheduleOperation::Enable {
            operation_id,
            schedule_id,
        },
        7 => ScheduleOperation::RunsList {
            schedule_id: draw_some(case, || schedule_id),
            state: draw_some(case, || leaf(json!(RUN_STATES[draw_index(case, 8)]))),
            limit,
            after_run_id: draw_some(case, || leaf(json!(draw_id(case)))),
        },
        _ => ScheduleOperation::RunShow {
            run_id: leaf(json!(draw_id(case))),
        },
    }
}

#[hegel::test(test_cases = 200)]
fn every_operation_survives_json_both_ways_inside_a_command(case: hegel::TestCase) {
    // Arrange: the command as built, before any wire form exists.
    let built = ScheduleCommand {
        caller: leaf(json!({"kind": "session", "session": target()})),
        operation: draw_operation(&case),
    };

    // Act
    let wire = serde_json::to_value(&built).unwrap();
    let decoded: ScheduleCommand = serde_json::from_value(wire.clone()).unwrap();

    // Assert: decoding gives back exactly what was built, so no field is lost on the way, and
    // the subject names what the wire named.
    assert_eq!(decoded, built);
    let command = decoded;
    let subject = command.operation.subject();
    let named = |field: &str| wire["operation"][field].as_str().map(str::to_owned);
    assert_eq!(
        subject.operation_id.map(|id| id.as_str().to_owned()),
        named("operationId")
    );
    assert_eq!(
        subject.schedule_id.map(|id| id.to_string()),
        named("scheduleId")
    );
    assert_eq!(
        subject.run_id.map(|id| id.as_str().to_owned()),
        named("runId")
    );
}

#[hegel::test(test_cases = 200)]
fn an_error_concerns_its_request_until_it_drops_or_swaps_an_identity(case: hegel::TestCase) {
    // Arrange: a passing outage; a write is resent with its operation id, a read as it is.
    let operation = draw_operation(&case);
    let subject = operation.subject();
    let retry = if operation.is_write() {
        ScheduleNextAction::RetrySameOperation
    } else {
        ScheduleNextAction::RetryRequest
    };
    let error = ScheduleOperationError::about(
        &operation,
        ScheduleErrorCode::CentralUnavailable,
        ScheduleErrorStage::Link,
        ScheduleErrorClass::BrieflyUnavailable {},
        retry,
    )
    .unwrap();
    let mut without_schedule = error.clone();
    without_schedule.schedule_id = None;
    let mut without_run = error.clone();
    without_run.run_id = None;
    let mut other_operation = error.clone();
    other_operation.operation_id = Some(OTHER_OPERATION.to_owned().try_into().unwrap());
    let mut extra_schedule = error.clone();
    extra_schedule.schedule_id = Some(draw_id(&case).try_into().unwrap());

    // Act and assert
    assert!(error.concerns(&subject));
    assert_eq!(
        without_schedule.concerns(&subject),
        subject.schedule_id.is_none()
    );
    assert_eq!(without_run.concerns(&subject), subject.run_id.is_none());
    assert!(!other_operation.concerns(&subject));
    // An unnamed schedule may be added (a refused create names the thread's holder); a named
    // one must be the one asked about.
    let same = subject.schedule_id.as_ref() == extra_schedule.schedule_id.as_ref();
    assert_eq!(
        extra_schedule.concerns(&subject),
        subject.schedule_id.is_none() || same
    );
}

const CHANGES: [(&str, &str); 4] = [
    ("updateInstruction", "instructionUpdated"),
    ("updateTimeout", "timeoutUpdated"),
    ("disable", "disabled"),
    ("enable", "enabled"),
];

/// A schedule in `state` whose next due time is `next_due`.
fn schedule_view_due(schedule_id: &str, state: &str, next_due: Value) -> Value {
    json!({
        "scheduleId": schedule_id, "target": target(), "threadOwnership": "ownThread",
        "timing": {"kind": "interval", "seconds": 900},
        "runTimeoutSeconds": 3600, "state": state,
        "creator": {"kind": "session", "session": target()},
        "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
        "nextDueAt": next_due, "endsAt": {"kind": "none"}, "updatedAt": "2030-01-01T10:00:00Z",
    })
}

/// A schedule in `state` as the schedule machine leaves it: an active one has its next
/// occurrence on the grid, a disabled or finished one has none.
fn schedule_view(schedule_id: &str, state: &str) -> Value {
    let next_due = if state == "active" {
        json!("2030-01-01T10:15:00Z")
    } else {
        Value::Null
    };
    schedule_view_due(schedule_id, state, next_due)
}

#[hegel::test(test_cases = 300)]
fn a_schedule_view_has_a_next_due_time_on_the_grid_exactly_when_it_is_active(
    case: hegel::TestCase,
) {
    // Arrange: a drawn state beside no due time, a grid mark, an off-grid minute or a time
    // with a fraction of a second.
    let state = LIFECYCLE[draw_index(&case, 2)];
    let minute = case.draw(gs::integers::<i64>().min_value(0).max_value(59));
    let (next_due, on_grid) = match draw_index(&case, 2) {
        0 => (Value::Null, false),
        1 => (
            json!(format!("2030-01-01T10:{minute:02}:00Z")),
            minute % 5 == 0,
        ),
        _ => (json!(format!("2030-01-01T10:{minute:02}:00.250Z")), false),
    };
    let wire = schedule_view_due(OTHER_OPERATION, state, next_due.clone());

    // Act: decoded whole, and built from its checked parts.
    let decoded = serde_json::from_value::<ScheduleSummaryView>(wire.clone());
    let parts: ScheduleSummaryParts = serde_json::from_value(wire.clone()).unwrap();
    let built = ScheduleSummaryView::try_from(parts);

    // Assert (schedules page, the schedule machine): an active schedule always has its next
    // occurrence on the UTC 5-minute grid; a disabled or finished one never has one.
    let agrees = match state {
        "active" => on_grid,
        _ => next_due.is_null(),
    };
    assert_eq!(decoded.is_ok(), agrees, "{wire}");
    assert_eq!(built.is_ok(), agrees, "{wire}");
    if let Ok(view) = decoded {
        assert_eq!(serde_json::to_value(&view).unwrap(), wire);
    }
}

#[hegel::test(test_cases = 300)]
fn a_lifecycle_answer_answers_only_its_own_operation_and_schedule(case: hegel::TestCase) {
    // Arrange: a change request, and an answer that is mostly its own (so the state rule is
    // reached often) and otherwise of a drawn kind for a drawn or the same id.
    let asked = draw_index(&case, 3);
    let (asked_kind, _) = CHANGES[asked];
    let own_answer = case.draw(gs::booleans());
    let (_, answer_kind) = CHANGES[if own_answer {
        asked
    } else {
        draw_index(&case, 3)
    }];
    let operation_id = draw_id(&case);
    let schedule_id = draw_id(&case);
    let mut request =
        json!({"kind": asked_kind, "operationId": operation_id, "scheduleId": schedule_id});
    match asked_kind {
        "updateInstruction" => request["instruction"] = json!("later text"),
        "updateTimeout" => request["runTimeoutSeconds"] = json!(600),
        _ => {}
    }
    let operation: ScheduleOperation = serde_json::from_value(request).unwrap();
    let same_operation = own_answer || case.draw(gs::booleans());
    let same_schedule = own_answer || case.draw(gs::booleans());
    let answered_operation = if same_operation {
        operation_id
    } else {
        draw_id(&case)
    };
    let answered_schedule = if same_schedule {
        schedule_id.clone()
    } else {
        draw_id(&case)
    };
    let state = LIFECYCLE[draw_index(&case, 2)];
    let answer: ScheduleAnswer = serde_json::from_value(json!({
        "kind": answer_kind, "operationId": answered_operation,
        "schedule": schedule_view(&answered_schedule, state),
    }))
    .unwrap();

    // Act
    let answers = answer.answers(&operation.subject());

    // Assert: the kind must pair with the request, both identities must be echoed, and the
    // schedule must be in a state the change can leave (schedules page: a disable leaves it
    // disabled; an enable leaves it active, or finished past its last occurrence).
    let paired = CHANGES.contains(&(asked_kind, answer_kind));
    let operation_echoed =
        operation.operation_id().map(|id| id.as_str()) == Some(answered_operation.as_str());
    let schedule_echoed = answered_schedule == schedule_id;
    let state_fits = match answer_kind {
        "disabled" => state == "disabled",
        "enabled" => state != "disabled",
        _ => true,
    };
    assert_eq!(
        answers,
        paired && operation_echoed && schedule_echoed && state_fits,
        "{asked_kind} answered by {answer_kind} with a {state} schedule"
    );
}

const CLASSES: [&str; 8] = [
    "invalidRequest",
    "notFound",
    "notPermitted",
    "preconditionFailed",
    "operationConflict",
    "brieflyUnavailable",
    "partlyApplied",
    "uncertain",
];
const EXTENTS: [&str; 3] = ["nothing", "someApplied", "unknown"];

/// The schedules page's rule: only a partly applied error changed something, and only an
/// uncertain one does not know.
fn stated_extent(class: &str) -> &'static str {
    match class {
        "partlyApplied" => "someApplied",
        "uncertain" => "unknown",
        _ => "nothing",
    }
}

const NEXT_ACTIONS: [&str; 7] = [
    "fixRequest",
    "refreshThenDecide",
    "retrySameOperation",
    "retryRequest",
    "chooseAnotherThread",
    "askOwner",
    "noneNeeded",
];

/// The steps each class allows, restated from the schedules page: an operation whose outcome
/// is partly saved or unknown is shown before anything else, never retried blind.
fn stated_next_actions(class: &str) -> &'static [&'static str] {
    match class {
        "invalidRequest" => &["fixRequest"],
        "notFound" => &["fixRequest", "refreshThenDecide"],
        "notPermitted" => &["askOwner"],
        "preconditionFailed" => &["refreshThenDecide", "noneNeeded"],
        "operationConflict" => &["chooseAnotherThread", "refreshThenDecide"],
        "brieflyUnavailable" => &["retrySameOperation", "retryRequest"],
        _ => &["refreshThenDecide"],
    }
}

/// A resend the caller can make with what the error names: with the same operation id only
/// when it names one (a write), and as a plain resend only when it names none (a read).
fn stated_resend_fits(next_action: &str, names_operation: bool) -> bool {
    match next_action {
        "retrySameOperation" => names_operation,
        "retryRequest" => !names_operation,
        _ => true,
    }
}

#[hegel::test(test_cases = 300)]
fn an_error_decodes_only_with_its_class_extent_and_an_allowed_next_action(case: hegel::TestCase) {
    // Arrange
    let class_kind = CLASSES[draw_index(&case, 7)];
    let extent = EXTENTS[draw_index(&case, 2)];
    let next_action = NEXT_ACTIONS[draw_index(&case, 6)];
    let names_operation = case.draw(gs::booleans());
    let mut class = json!({"kind": class_kind});
    match class_kind {
        "invalidRequest" => class["field"] = json!("timing.seconds"),
        "preconditionFailed" => {
            class["currentState"] = json!("finished");
            class["requiredState"] = json!("disabled");
        }
        _ => {}
    }
    let operation_id = if names_operation {
        json!(draw_id(&case))
    } else {
        Value::Null
    };
    let wire = json!({
        "code": "centralUnavailable", "stage": "link", "class": class,
        "scheduleId": draw_id(&case), "runId": null, "operationId": operation_id,
        "whatChanged": extent, "nextAction": next_action,
    });

    // Act
    let decoded = serde_json::from_value::<ScheduleOperationError>(wire);

    // Assert
    assert_eq!(
        decoded.is_ok(),
        stated_extent(class_kind) == extent
            && stated_next_actions(class_kind).contains(&next_action)
            && stated_resend_fits(next_action, names_operation),
        "{class_kind} {extent} {next_action} names operation {names_operation}"
    );
}

/// The fields each run state carries (schedules page, the run machine): started, ended,
/// missed reason, failure summary.
fn stated_fields(state: &str) -> [bool; 4] {
    match state {
        "running" => [true, false, false, false],
        "finished" | "timedOut" => [true, true, false, false],
        "failed" => [true, true, false, true],
        "missed" => [false, true, true, false],
        "startUnconfirmed" => [false, true, false, false],
        _ => [false, false, false, false],
    }
}

fn clock(minutes: i64) -> String {
    format!(
        "2030-01-01T{:02}:{:02}:00Z",
        minutes.div_euclid(60),
        minutes.rem_euclid(60)
    )
}

#[hegel::test(test_cases = 300)]
fn a_run_view_decodes_exactly_when_it_agrees_with_its_state_and_its_times_are_in_order(
    case: hegel::TestCase,
) {
    // Arrange: a state, either its own fields or drawn ones, a try count and drawn time steps.
    let state = RUN_STATES[draw_index(&case, 8)];
    let fields = if case.draw(gs::booleans()) {
        stated_fields(state)
    } else {
        [(); 4].map(|()| case.draw(gs::booleans()))
    };
    let retries = case.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let step =
        |case: &hegel::TestCase| case.draw(gs::integers::<i64>().min_value(-5).max_value(60));
    // Half the time a mark on the five-minute grid, otherwise any minute.
    let due = if case.draw(gs::booleans()) {
        600 + 5 * case.draw(gs::integers::<i64>().min_value(-1).max_value(12))
    } else {
        600 + step(&case)
    };
    let started = due + step(&case);
    let finished = (if fields[0] { started } else { due }) + step(&case);
    let latest = if fields[1] {
        finished
    } else if fields[0] {
        started
    } else {
        due
    };
    let updated = latest + step(&case);
    let present = |on: bool, value: Value| if on { value } else { Value::Null };
    let wire = json!({
        "runId": draw_id(&case), "scheduleId": draw_id(&case),
        "machineId": MACHINE, "sessionId": "provider/session-1", "state": state,
        "retryCount": retries, "dueAt": clock(due),
        "startedAt": present(fields[0], json!(clock(started))),
        "finishedAt": present(fields[1], json!(clock(finished))),
        "missedReason": present(fields[2], json!("sessionBusy")),
        "failureSummary": present(fields[3], json!("the model refused")),
        "updatedAt": clock(updated),
    });

    let shown = json!({"kind": "runShown", "run": wire, "frozenInstruction": "summarise"});

    // Act: the run as a list row and as the shown run.
    let decoded = serde_json::from_value::<ScheduleRunSummaryView>(wire.clone());
    let decoded_shown = serde_json::from_value::<ScheduleAnswer>(shown.clone());

    // Assert (schedules page, the run machine): a due run has made no try, a retrying one
    // waits for a retry (1 to 3), and every run is recorded for a mark on the 5-minute grid.
    let agrees = fields == stated_fields(state)
        && (state != "due" || retries == 0)
        && (state != "retrying" || retries >= 1)
        && due.rem_euclid(5) == 0
        && (!fields[0] || started >= due)
        && (!fields[1] || finished >= if fields[0] { started } else { due })
        && updated >= latest;
    assert_eq!(decoded.is_ok(), agrees, "{wire}");
    assert_eq!(decoded_shown.is_ok(), agrees, "{shown}");
    if let (Ok(view), Ok(answer)) = (decoded, decoded_shown) {
        assert_eq!(serde_json::to_value(&view).unwrap(), wire);
        assert_eq!(serde_json::to_value(&answer).unwrap(), shown);
    }
}
