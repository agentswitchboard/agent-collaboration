//! Reference selection from cf072a8d5 and an independent model of the columns an answer may change.
#![expect(
    clippy::unwrap_used,
    reason = "Malformed model inputs must fail their case."
)]

use central_link_protocol::{
    AttachmentGeneration, MAX_RECEIPTS, Receipt, ReceiptKind, ReceiptResult,
};
use serde_json::{Value, json};
use switchboard_machine_core_store::{
    DirectHandoff, HandoffReceiptState, InboxDecision, InboxRefusalReason, InboxStore, WakeHandoff,
};
use workspace_ids::MessageId;
use workspace_model::central_mail::MessageRefusal;

use super::receipt_fixtures::{NOW, StoredRow, at};

fn receipt(id: MessageId, generation: Option<u64>, kind: ReceiptKind) -> Receipt {
    Receipt {
        message_id: id,
        target_generation: generation.map(|n| AttachmentGeneration::try_from(n).unwrap()),
        kind,
    }
}

pub(super) async fn full_read_frame(store: &mut InboxStore) -> Vec<Receipt> {
    let pending = store.pending_receipts().await.unwrap().healthy;
    let direct = store.scan_direct_handoffs().await.unwrap().healthy;
    let wakes = store.scan_wake_handoffs().await.unwrap().healthy;
    let mut initial = Vec::new();
    for row in pending {
        let kind = match row.decision {
            InboxDecision::Accepted => ReceiptKind::Delivered {
                arrived_at: at(row.received_at_ms),
            },
            InboxDecision::Refused { reason } => ReceiptKind::Refused {
                reason: match reason {
                    InboxRefusalReason::SessionClosed => MessageRefusal::SessionClosed,
                    InboxRefusalReason::UnknownSession => MessageRefusal::UnknownSession,
                    InboxRefusalReason::AmbiguousSession => MessageRefusal::AmbiguousSession,
                },
            },
        };
        initial.push(receipt(row.message_id, row.target_generation, kind));
    }
    let mut wake_finals = Vec::new();
    for row in wakes {
        if !row.delivery_receipt_confirmed {
            continue;
        }
        let kind = match row.handoff {
            WakeHandoff::Seen {
                completed_at,
                receipt: HandoffReceiptState::Owed,
            } => ReceiptKind::Seen { completed_at },
            WakeHandoff::Refused {
                reason,
                receipt: HandoffReceiptState::Owed,
            } => ReceiptKind::Refused { reason },
            WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            } => ReceiptKind::NotKnown {},
            _ => continue,
        };
        wake_finals.push(receipt(row.message_id, row.target_generation, kind));
    }
    let mut direct_finals = Vec::new();
    for row in direct {
        let kind = match row.handoff {
            DirectHandoff::Seen {
                completed_at,
                receipt: HandoffReceiptState::Owed,
            } => ReceiptKind::Seen { completed_at },
            DirectHandoff::NoticeRefused {
                receipt: HandoffReceiptState::Owed,
                ..
            } => ReceiptKind::Refused {
                reason: MessageRefusal::CannotSteer,
            },
            _ => continue,
        };
        direct_finals.push((
            row.delivery_receipt_confirmed,
            receipt(row.message_id, row.target_generation, kind),
        ));
    }

    // Start with a full custody prefix, shortened by one if a wake can advance.
    // Yield its last place only if a direct final can still be sent without it.
    let capacity = MAX_RECEIPTS - usize::from(!wake_finals.is_empty());
    initial.truncate(capacity);
    if initial.len() == capacity
        && direct_finals.iter().any(|(confirmed, final_receipt)| {
            *confirmed
                || initial
                    .iter()
                    .take(capacity - 1)
                    .any(|r| r.message_id == final_receipt.message_id)
        })
    {
        initial.pop();
    }
    let mut frame = initial.clone();
    for (confirmed, final_receipt) in direct_finals {
        if confirmed
            || initial
                .iter()
                .any(|r| r.message_id == final_receipt.message_id)
        {
            frame.push(final_receipt);
        }
    }
    frame.truncate(capacity);
    frame.extend(wake_finals);
    frame.truncate(MAX_RECEIPTS);
    frame
}

fn final_answer(result: ReceiptResult) -> Value {
    match result {
        ReceiptResult::Recorded => json!({"kind":"recorded"}),
        ReceiptResult::AlreadySettled => json!({"kind":"rejected","reason":"alreadySettled"}),
        ReceiptResult::NoSuchMessage => json!({"kind":"rejected","reason":"noSuchMessage"}),
        ReceiptResult::NotApplicable => json!({"kind":"rejected","reason":"notApplicable"}),
    }
}

// Only the in-flight mutations made by the generator can invalidate a selected
// receipt. Missing rows stay missing. Compare raw bytes even for skipped answers.
pub(super) fn assert_settled(
    before: &[StoredRow],
    after: &[StoredRow],
    frame: &[Receipt],
    results: &[ReceiptResult],
) -> Vec<ReceiptResult> {
    assert_eq!(after.len(), before.len());
    let mut settled = Vec::new();
    for (old, actual) in before.iter().zip(after) {
        let mut expected = old.clone();
        let mut changed = false;
        if let Ok(mut state) = serde_json::from_str::<Value>(&old.state) {
            let generation = state.get("target_generation").and_then(Value::as_u64);
            for (sent, result) in frame.iter().zip(results) {
                if sent.message_id.as_str() != old.id
                    || generation != sent.target_generation.map(|g| g.get())
                {
                    continue;
                }
                let decision = matches!(sent.kind, ReceiptKind::Delivered { .. })
                    || state.pointer("/decision/kind") == Some(&json!("refused"));
                if decision {
                    *state.pointer_mut("/receipt/kind").unwrap() = json!("confirmed");
                } else {
                    let status = state.pointer_mut("/handoff/state/receipt").unwrap();
                    assert_eq!(*status, json!({"kind":"owed"}));
                    *status = final_answer(*result);
                    settled.push(*result);
                }
                changed = true;
            }
            if changed {
                // JSON key order can change on a legitimate state write.
                assert_eq!(
                    serde_json::from_str::<Value>(&actual.state).unwrap(),
                    state,
                    "{}",
                    old.id
                );
                expected.state.clone_from(&actual.state);
                expected.updated = NOW;
            }
        }
        assert_eq!(actual, &expected, "{}", old.id);
    }
    settled
}
