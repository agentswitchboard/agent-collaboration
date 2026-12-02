//! Hegel properties over arbitrary write sequences: the first write under an operation id is
//! applied, the same caller repeating the same request gets the recorded result back, and
//! every other reuse of the id is a conflict.
use super::*;
use crate::s4a_test_fixtures::{as_session, at, owner};
use hegel::generators as gs;
use std::collections::BTreeMap;
use workspace_model::s4a_wake_wire::{WakeAnswer, WakeErrorCode};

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

/// One of four writes under the drawn id: two sends that differ only in text, a pause and a
/// cancel of the same wake.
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
        _ => serde_json::json!({"kind": "cancel", "operationId": operation_id, "wakeId": wake_id}),
    };
    serde_json::from_value(value).unwrap()
}

fn result_for(operation: &WakeOperation) -> WakeResult {
    let id = operation.operation_id().unwrap().clone();
    WakeResult::Answered(WakeAnswer::Paused {
        operation_id: id,
        wake_id: "01890f2e-7b4c-7cc0-98c4-0000000000a1".parse().unwrap(),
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
            case.draw(gs::integers::<u8>().min_value(0).max_value(3)),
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

#[hegel::test]
fn the_fingerprint_separates_requests_and_ignores_nothing_they_carry(case: hegel::TestCase) {
    let id = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
    let first = case.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let second = case.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let left = request_fingerprint(&drawn_operation(id, first)).unwrap();
    let right = request_fingerprint(&drawn_operation(id, second)).unwrap();
    assert_eq!(left == right, first == second, "{first} {second}");
    assert_eq!(left.len(), 64);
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
