//! Tier 1: the schedule tools' edges. Every description states the schedule rules, every
//! argument object is closed and requires what its operation needs (a create's end above all),
//! an operation id is kept or minted once, refusals never echo instruction text, and a unit
//! answers through the port. What each state's text says is in `schedule_tool_text_test.rs`.
use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use serde_json::{Value, json};

use super::*;
use crate::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};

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
        ScheduleToolRefusal::SessionNotAdmitted,
        ScheduleToolRefusal::OperationIdUnavailable,
        ScheduleToolRefusal::UnexpectedReply,
        ScheduleToolRefusal::AnswerLost(LostAnswer::of(&operation)),
        ScheduleToolRefusal::AnswerLost(LostAnswer::Read {}),
        ScheduleToolRefusal::CentralBusy,
        ScheduleToolRefusal::WaitLineDeadline,
        ScheduleToolRefusal::LinkChanged,
        ScheduleToolRefusal::RunRetired,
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

#[test]
fn an_unadmitted_schedule_caller_is_told_to_admit_the_session_not_that_central_is_unreachable() {
    // Arrange
    let refused =
        ScheduleToolResult::<ScheduleAnswer>::Refused(ScheduleToolRefusal::SessionNotAdmitted);

    // Act
    let encoded = serde_json::to_value(ScheduleToolRefusal::SessionNotAdmitted).unwrap();
    let text = schedule_answer_text(&refused);

    // Assert
    assert_eq!(encoded, json!({"kind":"sessionNotAdmitted"}));
    assert_eq!(
        text,
        format!("{SESSION_NOT_ADMITTED_STATE}. {SESSION_NOT_ADMITTED_NEXT_STEP}")
    );
}

#[test]
fn an_unknown_schedule_caller_gets_the_shared_identity_and_admission_guidance() {
    let refused = ScheduleToolResult::<ScheduleAnswer>::Refused(ScheduleToolRefusal::Caller(
        MessageCallerRefusal::UnknownSession,
    ));

    assert_eq!(
        schedule_answer_text(&refused),
        format!(
            "No session on this Mac matches the reported id. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
        )
    );
}
