use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use serde_json::{Value, json};
use workspace_model::s4a_wake_wire::{
    WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeFieldName, WakeNextAction, WakeOperationKind,
};

use super::*;
use crate::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const MINTED: &str = "019f0000-0000-7000-8000-000000000002";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const DELIVERY: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn target() -> Value {
    json!({"machineId": MACHINE, "sessionId": "provider/session-1"})
}

fn send_arguments(text: &str) -> Value {
    json!({
        "callerSessionId": "provider/caller",
        "operationId": OPERATION,
        "target": target(),
        "timing": {"kind": "at", "at": "2030-01-01T00:05:00Z"},
        "expiry": {"kind": "none"},
        "text": text,
        "deliveryMode": "auto",
        "onExisting": "replace",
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

#[test]
fn every_wake_tool_description_states_the_r16_rules() {
    assert_eq!(
        WAKE_TOOLS.len(),
        14,
        "thirteen operations and the first-fire wait"
    );
    let names: BTreeSet<&str> = WAKE_TOOLS.iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), 14);
    assert!(names.contains("wake_retry_delivery"));
    assert!(names.contains("wake_discard_delivery"));
    for (name, description) in WAKE_TOOLS {
        for rule in [
            "UTC 5-minute grid",
            "refused, never rounded",
            "A one-shot wake is due within 7 days",
            "ends at most 24 hours after it is due",
            "repeating wake ends at most 7 days after it is made",
            "longer-lived work uses schedules",
            "arranged, never that the session accepted",
            "not for prompt-cache keep-warm",
        ] {
            assert!(description.contains(rule), "{name} states {rule}");
        }
    }
    for rule in [
        "5-minute grid",
        "never rounded",
        "due within 7 days",
        "24 hours after it is due",
        "ends at most 7 days after it is made",
        "schedules",
        "arranged, never accepted",
        "keep-warm",
    ] {
        assert!(WAKE_CLI_HELP.contains(rule), "CLI help states {rule}");
    }
    assert!(WAKE_DELIVERY_RECONCILE_DESCRIPTION.contains("never marks a delivery delivered"));
    assert!(WAKE_WAIT_FIRST_FIRE_DESCRIPTION.contains("1 to 1500, 60 by default"));
}

#[test]
fn argument_schemas_generate_with_their_required_fields_and_closed_objects() {
    let send = schemars::schema_for!(WakeSendArguments);
    let required = required_fields(&send);
    for field in [
        "target",
        "timing",
        "expiry",
        "text",
        "deliveryMode",
        "onExisting",
    ] {
        assert!(required.contains(field), "send requires {field}");
    }
    assert!(!required.contains("operationId"));
    assert!(!required.contains("generationGuard"));
    assert_eq!(send.as_value()["additionalProperties"], json!(false));
    let send_text = serde_json::to_string(&send).unwrap();
    assert!(send_text.contains("\"x-gridSeconds\":300"));
    // Seven days bounds when a wake is due, not how long it lives: a one-shot due at seven
    // days may end a day later.
    let timing = &send.as_value()["properties"]["timing"];
    assert_eq!(timing["x-maxDueHorizonSeconds"], json!(604_800));
    assert!(timing.get("x-maxLifetimeSeconds").is_none());

    let cases = [
        (schemars::schema_for!(WakeShowArguments), vec!["wakeId"]),
        (
            schemars::schema_for!(WakeLifecycleArguments),
            vec!["wakeId"],
        ),
        (
            schemars::schema_for!(WakeDeliveryListArguments),
            vec!["wakeId"],
        ),
        (
            schemars::schema_for!(WakeDeliveryShowArguments),
            vec!["deliveryId"],
        ),
        (
            schemars::schema_for!(WakeDeliveryWriteArguments),
            vec!["deliveryId"],
        ),
        (
            schemars::schema_for!(WakeOperationShowArguments),
            vec!["operationId"],
        ),
        (
            schemars::schema_for!(WakeWaitFirstFireArguments),
            vec!["wakeId"],
        ),
    ];
    for (schema, expected) in cases {
        let required = required_fields(&schema);
        for field in expected {
            assert!(required.contains(field), "{field} is required");
        }
        assert_eq!(schema.as_value()["additionalProperties"], json!(false));
    }
    let list = schemars::schema_for!(WakeListArguments);
    assert_eq!(list.as_value()["additionalProperties"], json!(false));
    let wait = serde_json::to_string(&schemars::schema_for!(WakeWaitFirstFireArguments)).unwrap();
    assert!(wait.contains("\"maximum\":1500"));
}

#[test]
fn arguments_refuse_unknown_fields_and_keep_or_mint_operation_ids() {
    let parsed: WakeSendArguments = serde_json::from_value(send_arguments("hello")).unwrap();
    let kept = parsed.clone().into_operation(|| operation_id(MINTED));
    assert_eq!(kept.operation_id(), Some(&operation_id(OPERATION)));
    let mut anonymous = parsed;
    anonymous.operation_id = None;
    let minted = anonymous.into_operation(|| operation_id(MINTED));
    assert_eq!(minted.operation_id(), Some(&operation_id(MINTED)));
    assert_eq!(minted.kind(), WakeOperationKind::Send);

    let mut marked = send_arguments("hello");
    marked["markDelivered"] = json!(true);
    assert!(serde_json::from_value::<WakeSendArguments>(marked).is_err());
    let mut without_expiry = send_arguments("hello");
    without_expiry.as_object_mut().unwrap().remove("expiry");
    assert!(serde_json::from_value::<WakeSendArguments>(without_expiry).is_err());
    let mut marked_expiry = send_arguments("hello");
    marked_expiry["expiry"] = json!({"kind": "none", "markDelivered": true});
    assert!(serde_json::from_value::<WakeSendArguments>(marked_expiry).is_err());

    let lifecycle: WakeLifecycleArguments =
        serde_json::from_value(json!({"callerSessionId": null, "wakeId": WAKE})).unwrap();
    for (change, kind) in [
        (WakeLifecycleChange::Cancel, WakeOperationKind::Cancel),
        (WakeLifecycleChange::Pause, WakeOperationKind::Pause),
        (WakeLifecycleChange::Resume, WakeOperationKind::Resume),
    ] {
        let operation = lifecycle
            .clone()
            .into_operation(change, || operation_id(MINTED));
        assert_eq!(operation.kind(), kind);
        assert_eq!(operation.subject().wake_id.unwrap().as_str(), WAKE);
    }
    let delivery: WakeDeliveryWriteArguments =
        serde_json::from_value(json!({"callerSessionId": null, "deliveryId": DELIVERY})).unwrap();
    for (change, kind) in [
        (
            WakeDeliveryChange::Reconcile,
            WakeOperationKind::DeliveryReconcile,
        ),
        (
            WakeDeliveryChange::Discard,
            WakeOperationKind::DeliveryDiscard,
        ),
        (
            WakeDeliveryChange::RetryDelivery,
            WakeOperationKind::RetryDelivery,
        ),
        (
            WakeDeliveryChange::DiscardDelivery,
            WakeOperationKind::DiscardDelivery,
        ),
    ] {
        assert_eq!(
            delivery
                .clone()
                .into_operation(change, || operation_id(MINTED))
                .kind(),
            kind
        );
    }
    let mut extra_wait = json!({"callerSessionId": null, "wakeId": WAKE});
    extra_wait["deliveredAt"] = json!("2030-01-01T00:05:00Z");
    assert!(serde_json::from_value::<WakeWaitFirstFireArguments>(extra_wait).is_err());
    assert!(
        serde_json::from_value::<WakeWaitFirstFireArguments>(
            json!({"callerSessionId": null, "wakeId": WAKE, "timeoutSeconds": 0})
        )
        .is_err()
    );
}

#[test]
fn refusals_round_trip_with_distinct_words_and_never_echo_request_text() {
    let secret = format!("ghp_{}", "PRIVATE-BODY-".repeat(300));
    let send: WakeSendArguments = serde_json::from_value(send_arguments(&secret)).unwrap();
    let operation = send.into_operation(|| operation_id(MINTED));
    let error = WakeOperationError::about(
        &operation,
        WakeErrorCode::LifetimeTooLong,
        WakeErrorStage::Admission,
        WakeErrorClass::InvalidRequest {
            field: WakeFieldName::ExpiryAt,
        },
        WakeNextAction::UseSchedule,
    )
    .unwrap();
    let refusals = [
        WakeToolRefusal::InvalidArguments,
        WakeToolRefusal::InvalidCaller,
        WakeToolRefusal::Caller(MessageCallerRefusal::UnknownSession),
        WakeToolRefusal::Front(MessageFrontRefusal::NotEnrolled),
        WakeToolRefusal::NoCentralLink,
        WakeToolRefusal::SessionNotAdmitted,
        WakeToolRefusal::OperationIdUnavailable,
        WakeToolRefusal::WaitCapacityReached,
        WakeToolRefusal::UnexpectedReply,
        WakeToolRefusal::AnswerLost(LostAnswer::of(&operation)),
        WakeToolRefusal::AnswerLost(LostAnswer::Read {}),
        WakeToolRefusal::CentralBusy,
        WakeToolRefusal::WaitLineDeadline,
        WakeToolRefusal::LinkChanged,
        WakeToolRefusal::RunRetired,
        WakeToolRefusal::TransportUnavailable,
        WakeToolRefusal::Operation(Box::new(error)),
    ];
    let mut words = BTreeSet::new();
    for refusal in refusals {
        let shown = refusal.to_string();
        let encoded = serde_json::to_string(&refusal).unwrap();
        for rendering in [&shown, &encoded, &format!("{refusal:?}")] {
            assert!(!rendering.contains("PRIVATE-BODY"), "{rendering}");
            assert!(!rendering.contains("ghp_"), "{rendering}");
        }
        assert!(words.insert(shown), "distinct words for {refusal:?}");
        assert_eq!(
            serde_json::from_str::<WakeToolRefusal>(&encoded).unwrap(),
            refusal
        );
    }
    // A lost write names its operation id, so it is recovered through wake_operation_show.
    let lost = WakeToolResult::<WakeAnswer>::Refused(WakeToolRefusal::AnswerLost(LostAnswer::of(
        &operation,
    )));
    let text = wake_answer_text(&lost);
    assert!(text.contains("wake_operation_show"), "{text}");
    assert!(text.contains(OPERATION), "{text}");
}

#[test]
fn a_lost_answer_names_the_operation_id_of_a_write_and_none_for_a_read() {
    // Arrange
    let send: WakeSendArguments = serde_json::from_value(send_arguments("hello")).unwrap();
    let mut anonymous = send;
    anonymous.operation_id = None;
    let minted = anonymous.into_operation(|| operation_id(MINTED));
    let list = WakeOperation::List {
        state: None,
        target: None,
        limit: Default::default(),
        after_wake_id: None,
    };
    let lookup = WakeOperation::OperationShow {
        operation_id: operation_id(OPERATION),
    };

    // Act and assert
    assert_eq!(
        LostAnswer::of(&minted),
        LostAnswer::Write {
            operation_id: operation_id(MINTED)
        }
    );
    assert_eq!(LostAnswer::of(&list), LostAnswer::Read {});
    assert_eq!(LostAnswer::of(&lookup), LostAnswer::Read {});
    let encoded =
        serde_json::to_value(WakeToolRefusal::AnswerLost(LostAnswer::of(&minted))).unwrap();
    assert_eq!(
        encoded,
        json!({"kind": "answerLost", "reason": {"kind": "write", "operationId": MINTED}})
    );
}

/// A wake unit stand-in that records what reached it and answers like Central would.
struct RecordingWakeUnit {
    seen: Mutex<Vec<WakeOperationKind>>,
}

impl WakeCoordinationPort for RecordingWakeUnit {
    fn run<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
        operation: WakeOperation,
    ) -> WakeOperationFuture<'call, WakeAnswer> {
        self.seen.lock().unwrap().push(operation.kind());
        let operation_id = operation.operation_id().cloned();
        Box::pin(async move {
            let answer = serde_json::from_value(json!({
                "kind": "created",
                "wakeId": WAKE,
                "operationId": operation_id,
                "deliveryMode": "auto",
                "timing": {"kind": "at", "at": "2030-01-01T00:05:00Z"},
                "nextDueAt": "2030-01-01T00:05:00Z",
                "expiresAt": "2030-01-02T00:05:00Z",
                "replacedWakeId": null,
            }))
            .map_err(|_| WakeToolRefusal::UnexpectedReply)?;
            Ok(answer)
        })
    }

    fn wait_first_fire<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
        wait: FirstFireWait,
    ) -> WakeOperationFuture<'call, FirstFireAnswer> {
        Box::pin(async move {
            if wait.timeout.get() > 1500 {
                return Err(WakeToolRefusal::InvalidArguments);
            }
            let cursor = FirstFireCursor::new("after-0".to_owned())
                .map_err(|_| WakeToolRefusal::UnexpectedReply)?;
            Ok(FirstFireAnswer::TimedOut { cursor })
        })
    }
}

#[test]
fn retry_and_discard_receipts_distinguish_scheduled_work_from_an_ending() {
    for (kind, phrase) in [
        ("deliveryRetryScheduled", "Scheduled one retry"),
        ("retiredDeliveryDiscarded", "Discarded retired delivery"),
    ] {
        let reply = serde_json::from_value(json!({
            "kind": kind, "operationId": OPERATION, "deliveryId": DELIVERY,
        }))
        .unwrap();
        let text = wake_answer_text(&WakeToolResult::Returned(reply));
        for expected in [phrase, OPERATION, DELIVERY] {
            assert!(text.contains(expected), "{text}");
        }
    }
}

#[test]
fn a_reconcile_that_queued_the_retry_never_reads_as_over() {
    // Arrange: the same evidence, once leaving the delivery queued for its one retry and once
    // ended (R10, R15).
    let answer = |state: &str| -> WakeToolResult<WakeAnswer> {
        WakeToolResult::Returned(
            serde_json::from_value(json!({
                "kind": "deliveryReconciled",
                "operationId": OPERATION,
                "deliveryId": DELIVERY,
                "evidence": {"kind": "notDelivered"},
                "state": state,
            }))
            .unwrap(),
        )
    };

    // Act
    let queued = wake_answer_text(&answer("undispatched"));
    let ended = wake_answer_text(&answer("notDelivered"));

    // Assert
    assert!(queued.contains(DELIVERY), "{queued}");
    assert!(queued.contains("queued for its one retry"), "{queued}");
    assert!(queued.contains("do not send it again"), "{queued}");
    assert!(!queued.contains("not delivered"), "{queued}");
    assert!(!queued.contains("ended"), "{queued}");
    assert!(
        ended.contains("ended without reaching the session"),
        "{ended}"
    );
    assert!(!ended.contains("retry"), "{ended}");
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
fn a_wake_unit_answers_through_the_port_and_receipts_say_arranged() {
    let unit = RecordingWakeUnit {
        seen: Mutex::new(Vec::new()),
    };
    let port: &dyn WakeCoordinationPort = &unit;
    let caller = AdmittedLocalSession::admitted_by_local_session_directory(
        serde_json::from_value(target()).unwrap(),
    );
    let send: WakeSendArguments = serde_json::from_value(send_arguments("hello")).unwrap();
    let result: WakeToolResult<WakeAnswer> =
        ready(port.run(&caller, send.into_operation(|| operation_id(MINTED)))).into();
    let text = wake_answer_text(&result);
    assert!(text.starts_with(&format!("Arranged wake {WAKE}")), "{text}");
    // The receipt is replayed for a repeated send, so it never states delivery status.
    assert!(!text.contains("Nothing is delivered yet"), "{text}");
    assert!(
        text.contains("confirms the arrangement only, never delivery or acceptance"),
        "{text}"
    );
    assert!(!text.contains("accepted"), "{text}");
    assert!(text.contains(OPERATION), "{text}");
    assert_eq!(*unit.seen.lock().unwrap(), [WakeOperationKind::Send]);

    let wait: WakeWaitFirstFireArguments =
        serde_json::from_value(json!({"callerSessionId": null, "wakeId": WAKE})).unwrap();
    let wait = wait.into_wait(|| operation_id(MINTED));
    assert_eq!(wait.timeout.get(), 60);
    assert_eq!(wait.wait_id, operation_id(MINTED));
    assert_eq!(wait.after_cursor, None);
    let waited: WakeToolResult<FirstFireAnswer> = ready(port.wait_first_fire(&caller, wait)).into();
    assert_eq!(
        first_fire_text(&waited),
        "Not fired yet. Continue with cursor after-0."
    );
    assert_eq!(MAX_FIRST_FIRE_WAITS_PER_ROUTER, 16);
}

#[test]
fn an_unadmitted_wake_caller_is_told_to_admit_the_session_not_that_central_is_unreachable() {
    // Arrange
    let refused = WakeToolResult::<WakeAnswer>::Refused(WakeToolRefusal::SessionNotAdmitted);

    // Act
    let encoded = serde_json::to_value(WakeToolRefusal::SessionNotAdmitted).unwrap();
    let text = wake_answer_text(&refused);

    // Assert
    assert_eq!(encoded, json!({"kind":"sessionNotAdmitted"}));
    assert_eq!(
        text,
        format!("{SESSION_NOT_ADMITTED_STATE}. {SESSION_NOT_ADMITTED_NEXT_STEP}")
    );
}

#[test]
fn an_unknown_wake_caller_gets_the_shared_identity_and_admission_guidance() {
    let refused = WakeToolResult::<WakeAnswer>::Refused(WakeToolRefusal::Caller(
        MessageCallerRefusal::UnknownSession,
    ));

    assert_eq!(
        wake_answer_text(&refused),
        format!(
            "No session on this Mac matches the reported id. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
        )
    );
}
