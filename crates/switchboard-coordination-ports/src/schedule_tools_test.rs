//! Tier 1: the schedule tools' edges. Every description states the schedule rules, every
//! argument object is closed and requires what its operation needs (a create's end above all),
//! an operation id is kept or minted once, refusals never echo instruction text, and the text
//! renderings say what a state means.
use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use serde_json::{Value, json};

use super::*;

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const MINTED: &str = "019f0000-0000-7000-8000-000000000002";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const RUN: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn target() -> Value {
    json!({"machineId": MACHINE, "sessionId": "provider/session-1"})
}

fn create_arguments(instruction: &str) -> Value {
    json!({
        "callerSessionId": "provider/caller",
        "operationId": OPERATION,
        "target": target(),
        "threadOwnership": "ownThread",
        "timing": {"kind": "interval", "seconds": 900},
        "endsAt": {"kind": "none"},
        "instruction": instruction,
    })
}

fn operation_id(raw: &str) -> OperationId {
    OperationId::try_from(raw.to_owned()).unwrap()
}

fn required_fields(schema: &schemars::Schema) -> BTreeSet<String> {
    schema.as_value()["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .collect()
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
fn every_schedule_tool_description_states_the_schedule_rules() {
    assert_eq!(SCHEDULE_TOOLS.len(), 9, "nine operations, one tool each");
    let names: BTreeSet<&str> = SCHEDULE_TOOLS.iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), 9);
    for (name, description) in SCHEDULE_TOOLS {
        for rule in [
            "UTC 5-minute grid",
            "refused, never rounded",
            "endsAt is required",
            "{\"kind\":\"none\"}",
            "owns its thread exclusively, forever",
            "disabling it does not release the thread",
            "retried up to 3 times at the next three 5-minute marks (15 minutes in all)",
            "opens its session automatically",
            "never echo instruction text or secrets",
        ] {
            assert!(description.contains(rule), "{name} states {rule}");
        }
    }
    for rule in [
        "5-minute grid",
        "never rounded",
        "--ends-at is required",
        "owns its thread forever",
        "retries up to 3 times",
        "15 minutes",
        "unloaded session",
        "never echo instruction text or secrets",
    ] {
        assert!(SCHEDULE_CLI_HELP.contains(rule), "CLI help states {rule}");
    }
    assert!(SCHEDULE_CREATE_DESCRIPTION.contains("3600 by default"));
    assert!(SCHEDULE_CREATE_DESCRIPTION.contains("never stopped"));
    assert!(SCHEDULE_UPDATE_INSTRUCTION_DESCRIPTION.contains("keep the text they froze"));
}

#[test]
fn argument_schemas_require_what_each_operation_needs_and_close_every_object() {
    let create = schemars::schema_for!(ScheduleCreateArguments);
    let required = required_fields(&create);
    for field in [
        "target",
        "threadOwnership",
        "timing",
        "endsAt",
        "instruction",
    ] {
        assert!(required.contains(field), "create requires {field}");
    }
    assert!(!required.contains("operationId"));
    assert!(!required.contains("runTimeoutSeconds"));
    assert_eq!(create.as_value()["additionalProperties"], json!(false));
    assert!(
        serde_json::to_string(&create)
            .unwrap()
            .contains("\"x-gridSeconds\":300")
    );

    let cases = [
        (
            schemars::schema_for!(ScheduleShowArguments),
            vec!["scheduleId"],
        ),
        (
            schemars::schema_for!(ScheduleUpdateInstructionArguments),
            vec!["scheduleId", "instruction"],
        ),
        (
            schemars::schema_for!(ScheduleUpdateTimeoutArguments),
            vec!["scheduleId", "runTimeoutSeconds"],
        ),
        (
            schemars::schema_for!(ScheduleChangeArguments),
            vec!["scheduleId"],
        ),
        (
            schemars::schema_for!(ScheduleRunShowArguments),
            vec!["runId"],
        ),
    ];
    for (schema, expected) in cases {
        let required = required_fields(&schema);
        for field in expected {
            assert!(required.contains(field), "{field} is required");
        }
        assert_eq!(schema.as_value()["additionalProperties"], json!(false));
    }
    for schema in [
        schemars::schema_for!(ScheduleListArguments),
        schemars::schema_for!(ScheduleRunsListArguments),
    ] {
        assert_eq!(schema.as_value()["additionalProperties"], json!(false));
        assert!(
            serde_json::to_string(&schema)
                .unwrap()
                .contains("\"maximum\":100")
        );
    }
}

#[test]
fn arguments_refuse_unknown_fields_and_a_missing_end_and_keep_or_mint_operation_ids() {
    let parsed: ScheduleCreateArguments =
        serde_json::from_value(create_arguments("summarise")).unwrap();
    let kept = parsed.clone().into_operation(|| operation_id(MINTED));
    assert_eq!(kept.operation_id(), Some(&operation_id(OPERATION)));
    let ScheduleOperation::Create {
        run_timeout_seconds,
        ..
    } = &kept
    else {
        panic!("a create argument makes a create");
    };
    assert_eq!(*run_timeout_seconds, RunTimeoutSeconds::DEFAULT);
    let mut anonymous = parsed;
    anonymous.operation_id = None;
    let minted = anonymous.into_operation(|| operation_id(MINTED));
    assert_eq!(minted.operation_id(), Some(&operation_id(MINTED)));

    let mut without_end = create_arguments("x");
    without_end.as_object_mut().unwrap().remove("endsAt");
    let mut marked_end = create_arguments("x");
    marked_end["endsAt"] = json!({"kind": "none", "extra": 1});
    let mut marked = create_arguments("x");
    marked["markRan"] = json!(true);
    let mut long_timeout = create_arguments("x");
    long_timeout["runTimeoutSeconds"] = json!(604_801);
    for refused in [without_end, marked_end, marked, long_timeout] {
        assert!(
            serde_json::from_value::<ScheduleCreateArguments>(refused.clone()).is_err(),
            "{refused}"
        );
    }

    let change: ScheduleChangeArguments =
        serde_json::from_value(json!({"callerSessionId": null, "scheduleId": SCHEDULE})).unwrap();
    for (change_kind, kind) in [
        (ScheduleChange::Disable, ScheduleOperationKind::Disable),
        (ScheduleChange::Enable, ScheduleOperationKind::Enable),
    ] {
        let operation = change
            .clone()
            .into_operation(change_kind, || operation_id(MINTED));
        assert_eq!(operation.kind(), kind);
        assert_eq!(operation.subject().schedule_id.unwrap().as_str(), SCHEDULE);
    }
    let runs: ScheduleRunsListArguments =
        serde_json::from_value(json!({"callerSessionId": null})).unwrap();
    assert_eq!(runs.limit.get(), 50);
    assert!(
        serde_json::from_value::<ScheduleRunsListArguments>(
            json!({"callerSessionId": null, "limit": 0})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ScheduleRunShowArguments>(
            json!({"callerSessionId": null, "runId": RUN, "markRan": true})
        )
        .is_err()
    );
}

#[test]
fn refusals_round_trip_with_distinct_words_and_never_echo_instruction_text() {
    let secret = format!("sk-live-{}", "PRIVATE-INSTRUCTION-".repeat(300));
    let create: ScheduleCreateArguments =
        serde_json::from_value(create_arguments(&secret)).unwrap();
    let operation = create.into_operation(|| operation_id(MINTED));
    let error = ScheduleOperationError::about(
        &operation,
        ScheduleErrorCode::InvalidTiming,
        ScheduleErrorStage::Admission,
        ScheduleErrorClass::InvalidRequest {
            field: ScheduleFieldName::TimingSeconds,
        },
        ScheduleNextAction::FixRequest,
    )
    .unwrap();
    let refusals = [
        ScheduleToolRefusal::InvalidArguments,
        ScheduleToolRefusal::InvalidCaller,
        ScheduleToolRefusal::Caller(MessageCallerRefusal::UnknownSession),
        ScheduleToolRefusal::Front(MessageFrontRefusal::NotEnrolled),
        ScheduleToolRefusal::NoCentralLink,
        ScheduleToolRefusal::OperationIdUnavailable,
        ScheduleToolRefusal::UnexpectedReply,
        ScheduleToolRefusal::AnswerLost(LostAnswer::of(&operation)),
        ScheduleToolRefusal::AnswerLost(LostAnswer::Read {}),
        ScheduleToolRefusal::TransportUnavailable,
        ScheduleToolRefusal::Operation(Box::new(error)),
    ];
    let mut words = BTreeSet::new();
    for refusal in refusals {
        let shown = refusal.to_string();
        let encoded = serde_json::to_string(&refusal).unwrap();
        let rendered = schedule_answer_text(&ScheduleToolResult::Refused(refusal.clone()));
        for rendering in [&shown, &encoded, &format!("{refusal:?}"), &rendered] {
            assert!(!rendering.contains("PRIVATE-INSTRUCTION"), "{rendering}");
            assert!(!rendering.contains("sk-live"), "{rendering}");
        }
        assert!(words.insert(shown), "distinct words for {refusal:?}");
        assert_eq!(
            serde_json::from_str::<ScheduleToolRefusal>(&encoded).unwrap(),
            refusal
        );
    }
    let failed = ScheduleToolResult::from(ScheduleResult::Failed(
        ScheduleOperationError::about(
            &operation,
            ScheduleErrorCode::ThreadOwnedByAnotherSchedule,
            ScheduleErrorStage::Admission,
            ScheduleErrorClass::OperationConflict {},
            ScheduleNextAction::ChooseAnotherThread,
        )
        .unwrap(),
    ));
    let text = schedule_answer_text(&failed);
    assert!(text.contains("threadOwnedByAnotherSchedule"), "{text}");
    assert!(text.contains("Target another session"), "{text}");
    assert!(!text.contains("PRIVATE-INSTRUCTION"), "{text}");
}

#[test]
fn a_lost_write_names_the_operation_id_it_was_sent_with_even_when_minted() {
    // Arrange: a create sent without an operation id, so the Router minted one.
    let mut create: ScheduleCreateArguments =
        serde_json::from_value(create_arguments("summarise")).unwrap();
    create.operation_id = None;
    let minted = create.into_operation(|| operation_id(MINTED));
    let list: ScheduleListArguments =
        serde_json::from_value(json!({"callerSessionId": null})).unwrap();

    // Act
    let lost = ScheduleToolRefusal::AnswerLost(LostAnswer::of(&minted));
    let text = schedule_answer_text(&ScheduleToolResult::Refused(lost.clone()));

    // Assert: the caller learns the minted id and resends with it, never without it.
    assert_eq!(
        LostAnswer::of(&minted),
        LostAnswer::Write {
            operation_id: operation_id(MINTED)
        }
    );
    assert!(text.contains(&format!("operationId {MINTED}")), "{text}");
    assert!(text.contains("never makes a second schedule"), "{text}");
    assert_eq!(
        serde_json::to_value(&lost).unwrap(),
        json!({"kind": "answerLost", "reason": {"kind": "write", "operationId": MINTED}})
    );
    assert_eq!(LostAnswer::of(&list.into_operation()), LostAnswer::Read {});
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
    // A miss names only its last try's reason; earlier tries may have failed otherwise.
    assert!(listed.contains("last try failed: session busy"), "{listed}");
    assert!(!listed.contains("every try"), "{listed}");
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

#[test]
fn an_error_says_a_next_step_the_caller_can_take_with_what_it_holds() {
    // Arrange: an uncertain create names no schedule; a read has no operation id.
    let create: ScheduleOperation = serde_json::from_value(json!({
        "kind": "create", "operationId": OPERATION, "target": target(),
        "threadOwnership": "ownThread", "timing": {"kind": "interval", "seconds": 900},
        "endsAt": {"kind": "none"}, "instruction": "summarise",
    }))
    .unwrap();
    let disable: ScheduleOperation = serde_json::from_value(
        json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}),
    )
    .unwrap();
    let run_show: ScheduleOperation =
        serde_json::from_value(json!({"kind": "runShow", "runId": RUN})).unwrap();
    let text = |operation: &ScheduleOperation, class, action| {
        let error = ScheduleOperationError::about(
            operation,
            ScheduleErrorCode::OutcomeUnknown,
            ScheduleErrorStage::Link,
            class,
            action,
        )
        .unwrap();
        schedule_answer_text(&ScheduleToolResult::from(ScheduleResult::Failed(error)))
    };

    // Act
    let uncertain_create = text(
        &create,
        ScheduleErrorClass::Uncertain {},
        ScheduleNextAction::RefreshThenDecide,
    );
    let uncertain_disable = text(
        &disable,
        ScheduleErrorClass::Uncertain {},
        ScheduleNextAction::RefreshThenDecide,
    );
    let unavailable_read = text(
        &run_show,
        ScheduleErrorClass::BrieflyUnavailable {},
        ScheduleNextAction::RetryRequest,
    );

    // Assert: a create that may have happened is looked for in the list, never shown by an
    // id the caller never received; a read is simply sent again.
    assert!(
        uncertain_create.contains("schedule_list"),
        "{uncertain_create}"
    );
    assert!(
        !uncertain_create.contains("schedule_show"),
        "{uncertain_create}"
    );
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

/// A schedule unit stand-in that records what reached it and answers like Central would.
struct RecordingScheduleUnit {
    seen: Mutex<Vec<ScheduleOperationKind>>,
}

impl ScheduleCoordinationPort for RecordingScheduleUnit {
    fn run<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
        operation: ScheduleOperation,
    ) -> ScheduleOperationFuture<'call, ScheduleAnswer> {
        self.seen.lock().unwrap().push(operation.kind());
        let operation_id = operation.operation_id().cloned();
        Box::pin(async move {
            serde_json::from_value(json!({
                "kind": "created",
                "operationId": operation_id,
                "schedule": schedule_view("active", "ownThread"),
            }))
            .map_err(|_| ScheduleToolRefusal::UnexpectedReply)
        })
    }
}

fn ready<Output>(future: impl Future<Output = Output>) -> Output {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the stand-in answers at first poll"),
    }
}

#[test]
fn a_schedule_unit_answers_through_the_port() {
    let unit = RecordingScheduleUnit {
        seen: Mutex::new(Vec::new()),
    };
    let port: &dyn ScheduleCoordinationPort = &unit;
    assert_eq!(port.check_available(), Ok(()));
    let caller = AdmittedLocalSession::admitted_by_local_session_directory(
        serde_json::from_value(target()).unwrap(),
    );
    let create: ScheduleCreateArguments =
        serde_json::from_value(create_arguments("summarise")).unwrap();
    let result: ScheduleToolResult<ScheduleAnswer> =
        ready(port.run(&caller, create.into_operation(|| operation_id(MINTED)))).into();
    let text = schedule_answer_text(&result);
    assert!(
        text.starts_with(&format!("Created schedule {SCHEDULE}.")),
        "{text}"
    );
    assert!(text.contains(OPERATION), "{text}");
    assert_eq!(*unit.seen.lock().unwrap(), [ScheduleOperationKind::Create]);
}
