//! Hegel properties over arbitrary write sequences: the first write under an operation id is
//! applied, the same caller repeating the same request gets the recorded result back, and
//! every other reuse of the id is a conflict.
use super::*;
use crate::s4a_test_fixtures::{as_session, at, owner};
use hegel::generators as gs;
use std::collections::BTreeMap;
use workspace_model::s4a_wake_wire::{WakeAnswer, WakeErrorCode, WakeLifecycleCommand};

fn drawn_caller(index: u8) -> WakeCaller {
    match index {
        0 => as_session("creator"),
        1 => as_session("target"),
        _ => owner(),
    }
}

fn operation_id(index: u8) -> String {
    format!("01890f2e-7b4c-7cc0-98c4-0000000000{:02x}", 0xf0 + index)
}

/// Exercise requests that differ only by text or the command on a shared subject.
fn drawn_operation(id: u8, payload: u8) -> WakeOperation {
    let operation_id = operation_id(id);
    let wake_id = "01890f2e-7b4c-7cc0-98c4-0000000000a1";
    let value = match payload {
        0 | 1 => serde_json::json!({
            "kind": "send", "operationId": operation_id,
            "target": {"machineId": "01890f2e-7b4c-7cc0-98c4-0000000000aa", "sessionId": "target"},
            "timing": {"kind": "interval", "seconds": 300},
            "expiry": {"kind": "at", "at": "2026-12-02T10:30:00Z"},
            "text": format!("text {payload}"), "deliveryMode": "queue", "onExisting": "refuse",
        }),
        2 => serde_json::json!({"kind": "pause", "operationId": operation_id, "wakeId": wake_id}),
        4 | 5 => serde_json::json!({
            "kind": if payload == 4 { "retryDelivery" } else { "discardDelivery" },
            "operationId": operation_id, "deliveryId": "01890f2e-7b4c-7cc0-98c4-0000000000d1",
        }),
        _ => serde_json::json!({"kind": "cancel", "operationId": operation_id, "wakeId": wake_id}),
    };
    serde_json::from_value(value).unwrap()
}

const WAKE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000a1";

/// The answer a write of this kind records.
fn result_for(operation: &WakeOperation) -> WakeResult {
    let operation_id = operation.operation_id().unwrap().clone();
    let wake_id = WAKE.parse().unwrap();
    WakeResult::Answered(match operation {
        WakeOperation::Send { timing, .. } => WakeAnswer::Created {
            wake_id,
            operation_id,
            delivery_mode: workspace_model::central_mail::MessageDelivery::Queue,
            timing: timing.clone(),
            next_due_at: at("2026-12-02T10:05:00Z"),
            expires_at: at("2026-12-02T10:30:00Z"),
            replaced_wake_id: None,
        },
        WakeOperation::Pause { .. } => WakeAnswer::Paused {
            operation_id,
            wake_id,
        },
        WakeOperation::RetryDelivery { delivery_id, .. } => WakeAnswer::DeliveryRetryScheduled {
            operation_id,
            delivery_id: delivery_id.clone(),
        },
        WakeOperation::DiscardDelivery { delivery_id, .. } => {
            WakeAnswer::RetiredDeliveryDiscarded {
                operation_id,
                delivery_id: delivery_id.clone(),
            }
        }
        WakeOperation::Cancel { .. }
        | WakeOperation::Resume { .. }
        | WakeOperation::List { .. }
        | WakeOperation::Show { .. }
        | WakeOperation::DeliveryList { .. }
        | WakeOperation::DeliveryShow { .. }
        | WakeOperation::DeliveryReconcile { .. }
        | WakeOperation::DeliveryDiscard { .. }
        | WakeOperation::OperationShow { .. } => WakeAnswer::Cancelled {
            operation_id,
            wake_id,
            delivery_outcome: workspace_model::s4a_wake_wire::CancelDeliveryOutcome::NoDelivery,
        },
    })
}

#[hegel::test]
fn a_reused_operation_id_replays_only_for_the_same_caller_and_request(case: hegel::TestCase) {
    let mut recorded: BTreeMap<String, RecordedReceipt> = BTreeMap::new();
    for _ in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(40)) {
        let caller = drawn_caller(case.draw(gs::integers::<u8>().min_value(0).max_value(2)));
        let id = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let operation = drawn_operation(
            id,
            case.draw(gs::integers::<u8>().min_value(0).max_value(5)),
        );
        let identity = OperationIdentity::of(&caller, &operation).unwrap().unwrap();
        let prior = recorded.get(&operation_id(id));
        let decision = decide_receipt(&identity, prior);
        match prior {
            None => {
                assert_eq!(decision, ReceiptDecision::Apply);
                let receipt = RecordedReceipt {
                    identity: identity.clone(),
                    result: result_for(&operation),
                    recorded_at: at("2026-12-02T10:00:00Z"),
                };
                // The receipt survives its stored form whole.
                assert_eq!(receipt.stored().unwrap().decode().unwrap(), receipt);
                recorded.insert(operation_id(id), receipt);
            }
            Some(first) => {
                let same_request = first.identity.caller_scope == identity.caller_scope
                    && first.identity.fingerprint == identity.fingerprint;
                if same_request {
                    assert_eq!(decision, ReceiptDecision::Replay(first.result.clone()));
                } else {
                    assert_eq!(decision, ReceiptDecision::Conflict);
                }
            }
        }
    }
}

/// Three ids by six writes on each side is 108 fixed pairs.
#[test]
fn the_fingerprint_separates_requests_and_ignores_nothing_they_carry() {
    for id in 0..=2 {
        for first in 0..=5 {
            for second in 0..=5 {
                let left = request_fingerprint(&drawn_operation(id, first)).unwrap();
                let right = request_fingerprint(&drawn_operation(id, second)).unwrap();
                assert_eq!(left == right, first == second, "{id} {first} {second}");
                assert_eq!(left.len(), 64);
            }
        }
    }
}

#[test]
fn a_receipt_naming_another_operation_is_corrupt() {
    let operation = drawn_operation(0, 2);
    let receipt = RecordedReceipt {
        identity: OperationIdentity::of(&owner(), &operation)
            .unwrap()
            .unwrap(),
        result: result_for(&drawn_operation(1, 2)),
        recorded_at: at("2026-12-02T10:00:00Z"),
    };
    assert!(matches!(
        receipt.stored().unwrap().decode(),
        Err(StoreFailure::Corrupt { .. })
    ));
    let error = crate::s4a_wake_errors::Refusal::operation_id_reused()
        .about(&operation)
        .unwrap();
    assert_eq!(error.code, WakeErrorCode::OperationIdReused);
}

#[test]
fn a_stored_receipt_whose_answer_belongs_to_another_kind_of_write_is_corrupt() {
    // Arrange: a send's receipt carrying a pause's answer under the send's own id.
    let send = drawn_operation(0, 0);
    let pause = drawn_operation(0, 2);
    let receipt = RecordedReceipt {
        identity: OperationIdentity::of(&owner(), &send).unwrap().unwrap(),
        result: result_for(&pause),
        recorded_at: at("2026-12-02T10:00:00Z"),
    };

    // Act
    let decoded = receipt.stored().unwrap().decode();

    // Assert
    assert!(
        matches!(decoded, Err(StoreFailure::Corrupt { .. })),
        "{decoded:?}"
    );
    let fitting = RecordedReceipt {
        result: result_for(&send),
        ..receipt
    };
    assert_eq!(fitting.stored().unwrap().decode().unwrap(), fitting);
}

#[test]
fn a_finished_receipt_is_recorded_only_under_the_command_it_names() {
    // Arrange: a pause Central answered by finishing the wake.
    let pause = drawn_operation(2, 2);
    let finished = |requested| {
        WakeResult::Answered(WakeAnswer::Finished {
            operation_id: pause.operation_id().unwrap().clone(),
            requested,
            wake_id: WAKE.parse().unwrap(),
            reason: workspace_model::automation_timing::FinishReason::TimeLimit,
            latest_change_id: "01890f2e-7b4c-7cc0-98c4-0000000000e9".parse().unwrap(),
            delivery_outcome: workspace_model::s4a_wake_wire::CancelDeliveryOutcome::NoDelivery,
        })
    };
    let receipt = |result| RecordedReceipt {
        identity: OperationIdentity::of(&owner(), &pause).unwrap().unwrap(),
        result,
        recorded_at: at("2026-12-02T10:00:00Z"),
    };
    let own = receipt(finished(WakeLifecycleCommand::Pause));

    // Act / Assert
    assert_eq!(own.stored().unwrap().decode().unwrap(), own);
    assert!(replay_fits(&own.result, &pause.subject()));
    let other = receipt(finished(WakeLifecycleCommand::Resume));
    assert!(matches!(
        other.stored().unwrap().decode(),
        Err(StoreFailure::Corrupt { .. })
    ));
}

#[test]
fn a_replayed_answer_must_answer_the_request_that_asks_for_it() {
    // Arrange: a cancel's recorded answer names its wake; the same id asked about another.
    let cancel = drawn_operation(1, 3);
    let recorded = result_for(&cancel);
    let other_wake: WakeOperation = serde_json::from_value(serde_json::json!({
        "kind": "cancel", "operationId": operation_id(1),
        "wakeId": "01890f2e-7b4c-7cc0-98c4-0000000000a2",
    }))
    .unwrap();

    // Act / Assert
    assert!(replay_fits(&recorded, &cancel.subject()));
    assert!(!replay_fits(&recorded, &other_wake.subject()));
    assert!(!replay_fits(&recorded, &drawn_operation(1, 2).subject()));
}
