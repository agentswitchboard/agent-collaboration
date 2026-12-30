use super::schema_mirrors::{ExpiryRuleSchema, FinishReasonSchema, WakeStateSchema};
use super::{
    FirstFireAnswer, FirstFireCursor, FirstFireWaitSeconds, OperationId, WaitFirstFireRequest,
    WakeAnswer, WakeChangeExtent, WakeCommand, WakeErrorClass, WakeErrorCode, WakeErrorStage,
    WakeFieldName, WakeNextAction, WakeOperation, WakeOperationError, WakeOperationKind,
    WakePageLimit,
};
use crate::automation_timing::{DeliveryId, ExpiryRule, FinishReason, WakeState};
use serde_json::{Value, json};
use workspace_ids::WakeId;

const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER_OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
const WAKE: &str = "019f0000-0000-7000-8000-000000000003";
const OTHER_WAKE: &str = "019f0000-0000-7000-8000-000000000004";
const DELIVERY: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";
const CHANGE: &str = "019f0000-0000-7000-8000-000000000007";
const GUARD: &str = "019f0000-0000-7000-8000-000000000008";

fn target() -> Value {
    json!({"machineId": MACHINE, "sessionId": "provider/session-1"})
}

fn send_operation(text: &str) -> Value {
    json!({
        "kind": "send",
        "operationId": OPERATION,
        "target": target(),
        "timing": {"kind": "interval", "seconds": 900},
        "expiry": {"kind": "at", "at": "2030-01-03T00:00:00Z"},
        "text": text,
        "deliveryMode": "queue",
        "generationGuard": GUARD,
        "onExisting": "refuse",
    })
}

fn every_operation() -> Vec<Value> {
    vec![
        send_operation("check the build"),
        json!({"kind": "list", "state": "active", "target": target(), "limit": 20, "afterWakeId": WAKE}),
        json!({"kind": "show", "wakeId": WAKE}),
        json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE, "expectedChangeId": CHANGE}),
        json!({"kind": "pause", "operationId": OPERATION, "wakeId": WAKE, "expectedChangeId": CHANGE}),
        json!({"kind": "resume", "operationId": OPERATION, "wakeId": WAKE, "expectedChangeId": CHANGE}),
        json!({"kind": "deliveryList", "wakeId": WAKE, "limit": 10, "afterDeliveryId": DELIVERY}),
        json!({"kind": "deliveryShow", "deliveryId": DELIVERY}),
        json!({"kind": "deliveryReconcile", "operationId": OPERATION, "deliveryId": DELIVERY}),
        json!({"kind": "deliveryDiscard", "operationId": OPERATION, "deliveryId": DELIVERY}),
        json!({"kind": "retryDelivery", "operationId": OPERATION, "deliveryId": DELIVERY}),
        json!({"kind": "discardDelivery", "operationId": OPERATION, "deliveryId": DELIVERY}),
        json!({"kind": "operationShow", "operationId": OPERATION}),
    ]
}

fn parse_operation(wire: Value) -> WakeOperation {
    serde_json::from_value(wire).unwrap()
}

fn operation_id(raw: &str) -> OperationId {
    OperationId::try_from(raw.to_owned()).unwrap()
}

#[test]
fn every_operation_round_trips_and_refuses_unknown_fields() {
    let operations = every_operation();
    let mut kinds = Vec::new();
    for wire in operations {
        let operation = parse_operation(wire.clone());
        assert_eq!(serde_json::to_value(&operation).unwrap(), wire);
        kinds.push(operation.kind());

        let mut extra = wire;
        extra["markDelivered"] = json!(true);
        assert!(serde_json::from_value::<WakeOperation>(extra).is_err());
    }
    assert_eq!(kinds.len(), 13);
    kinds.dedup();
    assert_eq!(kinds.len(), 13, "each wire form is a distinct operation");

    let command = json!({
        "caller": {"kind": "owner", "personId": GUARD},
        "operation": {"kind": "show", "wakeId": WAKE},
    });
    let parsed: WakeCommand = serde_json::from_value(command.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), command);
    let mut sender_on_send = send_operation("hello");
    sender_on_send["sender"] = json!({"kind": "owner", "personId": GUARD});
    assert!(serde_json::from_value::<WakeOperation>(sender_on_send).is_err());
}

type DecodeCheck = fn(Value) -> bool;

#[test]
fn empty_struct_variants_refuse_unknown_fields() {
    let accepted: [(Value, DecodeCheck); 4] = [
        (json!({"kind": "operationConflict"}), |wire| {
            serde_json::from_value::<WakeErrorClass>(wire).is_ok()
        }),
        (json!({"kind": "paused"}), |wire| {
            serde_json::from_value::<FirstFireAnswer>(wire).is_ok()
        }),
        (json!({"kind": "noEvidence"}), |wire| {
            serde_json::from_value::<super::DeliveryEvidence>(wire).is_ok()
        }),
        (json!({"status": "notFound"}), |wire| {
            serde_json::from_value::<super::WakeOperationStatus>(wire).is_ok()
        }),
    ];
    for (wire, decodes) in accepted {
        assert!(decodes(wire.clone()), "{wire} decodes");
        let mut extra = wire;
        extra["detail"] = json!("anything");
        assert!(!decodes(extra.clone()), "{extra} is refused");
    }
}

#[test]
fn required_fields_are_refused_when_missing_and_optional_ones_default() {
    for field in [
        "operationId",
        "target",
        "timing",
        "expiry",
        "text",
        "deliveryMode",
        "onExisting",
    ] {
        let mut wire = send_operation("hello");
        wire.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<WakeOperation>(wire).is_err(),
            "send without {field} is refused"
        );
    }
    let mut unguarded = send_operation("hello");
    unguarded.as_object_mut().unwrap().remove("generationGuard");
    assert!(serde_json::from_value::<WakeOperation>(unguarded).is_ok());
    assert!(
        serde_json::from_value::<WakeOperation>(json!({"kind": "cancel", "wakeId": WAKE})).is_err()
    );

    let listed = parse_operation(json!({"kind": "list"}));
    let WakeOperation::List { limit, .. } = listed else {
        panic!("a list decodes as a list");
    };
    assert_eq!(limit.get(), 50);
    let wait: WaitFirstFireRequest = serde_json::from_value(json!({
        "caller": {"kind": "session", "session": target()},
        "waitId": OPERATION,
        "wakeId": WAKE,
    }))
    .unwrap();
    assert_eq!(wait.timeout_seconds.get(), 60);
    assert_eq!(wait.after_cursor, None);
    assert!(
        serde_json::from_value::<WaitFirstFireRequest>(json!({
            "caller": {"kind": "session", "session": target()},
            "wakeId": WAKE,
        }))
        .is_err(),
        "a wait names its own wait id"
    );
}

#[test]
fn bounded_values_refuse_what_lies_outside_their_bounds() {
    assert!(WakePageLimit::new(0).is_err());
    assert!(WakePageLimit::new(101).is_err());
    assert_eq!(WakePageLimit::new(100).unwrap().get(), 100);
    assert!(FirstFireWaitSeconds::new(0).is_err());
    assert!(FirstFireWaitSeconds::new(1501).is_err());
    assert_eq!(FirstFireWaitSeconds::new(1500).unwrap().get(), 1500);
    assert!(FirstFireCursor::new(String::new()).is_err());
    assert!(FirstFireCursor::new("has space".to_owned()).is_err());
    assert!(FirstFireCursor::new("a".repeat(129)).is_err());
    assert!(FirstFireCursor::new("c_0-9".to_owned()).is_ok());

    let mut v4 = send_operation("hello");
    v4["operationId"] = json!("00000000-0000-4000-8000-000000000001");
    assert!(serde_json::from_value::<WakeOperation>(v4).is_err());
    assert!(serde_json::from_value::<WakeOperation>(json!({"kind": "list", "limit": 0})).is_err());
    assert!(
        serde_json::from_value::<WaitFirstFireRequest>(json!({
            "caller": {"kind": "session", "session": target()},
            "waitId": OPERATION,
            "wakeId": WAKE,
            "timeoutSeconds": 1501,
        }))
        .is_err()
    );
}

#[test]
fn schemas_state_the_grid_and_the_limits() {
    let command = serde_json::to_string(&schemars::schema_for!(WakeCommand)).unwrap();
    for stated in [
        "\"x-gridSeconds\":300",
        "\"x-maxDueHorizonSeconds\":604800",
        "UTC 5-minute grid",
        "refused, never rounded",
        "at most 7 days",
        "schedules",
        "\"maximum\":100",
    ] {
        assert!(command.contains(stated), "command schema states {stated}");
    }
    let wait = serde_json::to_value(schemars::schema_for!(WaitFirstFireRequest)).unwrap();
    let timeout = &wait["$defs"]["FirstFireWaitSeconds"];
    assert_eq!(timeout["minimum"], json!(1));
    assert_eq!(timeout["maximum"], json!(1500));
    assert_eq!(timeout["default"], json!(60));
    assert_eq!(wait["required"], json!(["caller", "waitId", "wakeId"]));

    let send = serde_json::to_value(schemars::schema_for!(WakeOperation)).unwrap();
    let send_variant = send["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["properties"]["kind"]["const"] == json!("send"))
        .unwrap();
    let mut required: Vec<&str> = send_variant["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    required.sort_unstable();
    assert_eq!(
        required,
        [
            "deliveryMode",
            "expiry",
            "kind",
            "onExisting",
            "operationId",
            "target",
            "text",
            "timing"
        ]
    );
    assert_eq!(send_variant["additionalProperties"], json!(false));
    // Seven days bounds when a one-shot is due and how long a repeating wake lives; a one-shot
    // ends at most a day after it is due, so it may end past seven days. Each hint names the
    // limit it states, and no hint claims one lifetime for both.
    let properties = &send_variant["properties"];
    assert_eq!(
        properties["timing"]["x-maxDueHorizonSeconds"],
        json!(604_800)
    );
    assert!(properties["timing"].get("x-maxLifetimeSeconds").is_none());
    let expiry = &properties["expiry"];
    assert!(expiry.get("x-maxLifetimeSeconds").is_none(), "{expiry}");
    assert_eq!(expiry["x-maxOneShotExpiryAfterDueSeconds"], json!(86_400));
    assert_eq!(expiry["x-maxRepeatingLifetimeSeconds"], json!(604_800));
}

// Exhaustive, wildcard-free mirrors: a new domain variant stops this test compiling until its
// schema mirror (and the sample list below) is updated with it.
fn finish_reason_mirror(reason: FinishReason) -> FinishReasonSchema {
    match reason {
        FinishReason::Completed => FinishReasonSchema::Completed,
        FinishReason::TimeLimit => FinishReasonSchema::TimeLimit,
    }
}

fn wake_state_mirror(state: WakeState) -> WakeStateSchema {
    match state {
        WakeState::Active => WakeStateSchema::Active {},
        WakeState::Paused => WakeStateSchema::Paused {},
        WakeState::Cancelled => WakeStateSchema::Cancelled {},
        WakeState::Finished { reason } => WakeStateSchema::Finished {
            reason: finish_reason_mirror(reason),
        },
    }
}

fn expiry_mirror(rule: &ExpiryRule) -> ExpiryRuleSchema {
    match rule {
        ExpiryRule::None => ExpiryRuleSchema::None,
        ExpiryRule::At { at } => ExpiryRuleSchema::At { at: *at },
        ExpiryRule::After { seconds } => ExpiryRuleSchema::After { seconds: *seconds },
    }
}

#[test]
fn schema_mirrors_serialize_exactly_as_the_domain_types() {
    let states = [
        WakeState::Active,
        WakeState::Paused,
        WakeState::Cancelled,
        WakeState::Finished {
            reason: FinishReason::Completed,
        },
        WakeState::Finished {
            reason: FinishReason::TimeLimit,
        },
    ];
    for domain in states {
        assert_eq!(
            serde_json::to_value(domain).unwrap(),
            serde_json::to_value(wake_state_mirror(domain)).unwrap()
        );
    }
    let at = "2030-01-01T00:05:00Z".parse().unwrap();
    let expiries = [
        ExpiryRule::None,
        ExpiryRule::At { at },
        ExpiryRule::After { seconds: 600 },
    ];
    for domain in expiries {
        assert_eq!(
            serde_json::to_value(&domain).unwrap(),
            serde_json::to_value(expiry_mirror(&domain)).unwrap()
        );
    }
}

#[test]
fn a_creation_answer_says_arranged_and_carries_no_acceptance() {
    let created: WakeAnswer = serde_json::from_value(json!({
        "kind": "created",
        "wakeId": WAKE,
        "operationId": OPERATION,
        "deliveryMode": "auto",
        "timing": {"kind": "after", "seconds": 600},
        "nextDueAt": "2030-01-01T00:10:00Z",
        "expiresAt": "2030-01-02T00:10:00Z",
        "replacedWakeId": null,
    }))
    .unwrap();
    let wire = serde_json::to_value(&created).unwrap();
    let mut fields: Vec<&String> = wire.as_object().unwrap().keys().collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "deliveryMode",
            "expiresAt",
            "kind",
            "nextDueAt",
            "operationId",
            "replacedWakeId",
            "timing",
            "wakeId"
        ]
    );
    let mut accepted = wire;
    accepted["acceptedAt"] = json!("2030-01-01T00:10:00Z");
    assert!(serde_json::from_value::<WakeAnswer>(accepted).is_err());
}

#[test]
fn an_error_never_echoes_message_text() {
    let secret = format!("sk-live-{}", "PRIVATE-BODY-".repeat(400));
    let send = parse_operation(send_operation(&secret));
    assert!(serde_json::from_value::<WakeFieldName>(json!(secret)).is_err());
    assert!(serde_json::from_value::<WakeFieldName>(json!("a body with spaces")).is_err());

    let error = WakeOperationError::about(
        &send,
        WakeErrorCode::TimingOffGrid,
        WakeErrorStage::Admission,
        WakeErrorClass::InvalidRequest {
            field: WakeFieldName::TimingSeconds,
        },
        WakeNextAction::FixRequest,
    )
    .unwrap();
    let shown = error.to_string();
    let debugged = format!("{error:?}");
    let encoded = serde_json::to_string(&error).unwrap();
    for rendering in [&shown, &debugged, &encoded] {
        assert!(!rendering.contains("PRIVATE-BODY"), "{rendering}");
        assert!(!rendering.contains("sk-live"), "{rendering}");
    }
    assert_eq!(
        shown,
        format!(
            "wake operation failed: timingOffGrid at admission; invalid field timing.seconds; \
             operation {OPERATION}; changed: nothing; next: fixRequest"
        )
    );
    assert_eq!(error.what_changed, WakeChangeExtent::Nothing);
}

#[test]
fn answers_and_errors_match_only_their_own_request() {
    let cancel =
        parse_operation(json!({"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE}));
    let subject = cancel.subject();
    assert_eq!(subject.kind, WakeOperationKind::Cancel);
    let wake = |raw: &str| WakeId::try_from(raw.to_owned()).unwrap();

    let dropped = super::CancelDeliveryOutcome::Dropped;
    let own = WakeAnswer::Cancelled {
        operation_id: operation_id(OPERATION),
        wake_id: wake(WAKE),
        delivery_outcome: dropped,
    };
    assert!(own.answers(&subject));
    let other_wake = WakeAnswer::Cancelled {
        operation_id: operation_id(OPERATION),
        wake_id: wake(OTHER_WAKE),
        delivery_outcome: dropped,
    };
    assert!(!other_wake.answers(&subject));
    let other_operation = WakeAnswer::Cancelled {
        operation_id: operation_id(OTHER_OPERATION),
        wake_id: wake(WAKE),
        delivery_outcome: dropped,
    };
    assert!(!other_operation.answers(&subject));
    let other_kind = WakeAnswer::Paused {
        operation_id: operation_id(OPERATION),
        wake_id: wake(WAKE),
    };
    assert!(!other_kind.answers(&subject));

    let conflict = WakeOperationError::about(
        &cancel,
        WakeErrorCode::ChangeMoved,
        WakeErrorStage::Lifecycle,
        WakeErrorClass::OperationConflict {},
        WakeNextAction::RefreshThenDecide,
    )
    .unwrap();
    assert!(conflict.concerns(&subject));
    let mut misaddressed = conflict.clone();
    misaddressed.operation_id = Some(operation_id(OTHER_OPERATION));
    assert!(!misaddressed.concerns(&subject));
    let mut other_wake_error = conflict;
    other_wake_error.wake_id = Some(wake(OTHER_WAKE));
    assert!(!other_wake_error.concerns(&subject));

    let send = parse_operation(send_operation("hello"));
    let mut slot_taken = WakeOperationError::about(
        &send,
        WakeErrorCode::WakeExists,
        WakeErrorStage::Admission,
        WakeErrorClass::PreconditionFailed {
            current_state: super::WakeObservedState::Wake {
                state: WakeState::Active,
            },
            required_state: super::WakeObservedState::Wake {
                state: WakeState::Cancelled,
            },
        },
        WakeNextAction::RefreshThenDecide,
    )
    .unwrap();
    slot_taken.wake_id = Some(wake(OTHER_WAKE));
    assert!(slot_taken.concerns(&send.subject()));

    let delivery = DeliveryId::try_from(DELIVERY.to_owned()).unwrap();
    let discard = parse_operation(
        json!({"kind": "deliveryDiscard", "operationId": OPERATION, "deliveryId": DELIVERY}),
    );
    assert_eq!(discard.subject().delivery_id, Some(delivery));
    assert!(discard.is_write());
    assert!(
        !parse_operation(json!({"kind": "operationShow", "operationId": OPERATION})).is_write()
    );
}

#[test]
fn retired_delivery_answers_require_the_exact_operation_and_delivery() {
    for (kind, answer_kind) in [
        ("retryDelivery", "deliveryRetryScheduled"),
        ("discardDelivery", "retiredDeliveryDiscarded"),
    ] {
        let answer: WakeAnswer = serde_json::from_value(json!({
            "kind": answer_kind, "operationId": OPERATION, "deliveryId": DELIVERY,
        }))
        .unwrap();
        assert_eq!(
            answer.recorded_operation_id(),
            Some(&operation_id(OPERATION))
        );
        for asked in ["retryDelivery", "discardDelivery", "deliveryDiscard"] {
            for id in [OPERATION, OTHER_OPERATION] {
                for target in [DELIVERY, OTHER_WAKE] {
                    let request = parse_operation(json!({
                        "kind": asked, "operationId": id, "deliveryId": target,
                    }));
                    assert!(request.is_write());
                    assert_eq!(
                        answer.answers(&request.subject()),
                        asked == kind && id == OPERATION && target == DELIVERY
                    );
                }
            }
        }
    }
}

#[test]
fn what_changed_follows_the_error_class() {
    let field = WakeFieldName::ExpiryAt;
    for (class, extent) in [
        (
            WakeErrorClass::InvalidRequest { field },
            WakeChangeExtent::Nothing,
        ),
        (
            WakeErrorClass::OperationConflict {},
            WakeChangeExtent::Nothing,
        ),
        (
            WakeErrorClass::BrieflyUnavailable {},
            WakeChangeExtent::Nothing,
        ),
        (
            WakeErrorClass::PartlyApplied {},
            WakeChangeExtent::SomeApplied,
        ),
        (WakeErrorClass::Uncertain {}, WakeChangeExtent::Unknown),
    ] {
        assert_eq!(class.what_changed(), extent);
    }
    let finished = FirstFireAnswer::FinishedWithoutFiring {
        reason: FinishReason::TimeLimit,
    };
    assert_eq!(
        serde_json::to_value(finished).unwrap(),
        json!({"kind": "finishedWithoutFiring", "reason": "timeLimit"})
    );
}
