#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    reason = "Fixture setup and receipts must succeed."
)]
//! Final wake receipts make progress while both custody and direct mail have a full queue.

use std::sync::Arc;

use central_link_client::{
    ClientAction, CorrelatedReceiptResults, LinkClient, LinkLaneDisposition,
};
use central_link_protocol::{MAX_RECEIPTS, Receipt, ReceiptKind, ReceiptResult};
use chrono::TimeDelta;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffChange, HandoffCommit, HandoffReceiptState, InboxDecision,
    InboxOfferExpiry, InboxStore, MachineLocalStore, WakeHandoff,
};
use switchboard_message_custody::receipt_delivery::{ReceiptDelivery, ReceiptFrameOutcome};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    PostText, Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord, MessageRefusal},
};

use super::inbox_custody::recipient_session;

fn message_id(number: usize) -> MessageId {
    format!("019f0000-0000-7000-8000-{number:012x}")
        .parse()
        .unwrap()
}

async fn keep(
    store: &mut InboxStore,
    target: &SessionRef,
    id: MessageId,
    body: MessageBody,
    at: Timestamp,
    expiry: InboxOfferExpiry,
) {
    let record = MessageRecord::queued_central(id, target.clone(), body, at);
    store
        .record_delivery(
            &record,
            InboxDecision::Accepted,
            at.timestamp_millis(),
            expiry,
        )
        .await
        .unwrap();
}

fn wake_body() -> MessageBody {
    MessageBody::Wake {
        wake_id: "019f0000-0000-7000-8000-000000000061".parse().unwrap(),
        text: PostText::try_from("a wake".to_owned()).unwrap(),
        delivery: Some(MessageDelivery::Auto),
        generation_guard: None,
    }
}

#[tokio::test]
async fn a_confirmed_wake_has_room_and_an_unconfirmed_wake_waits_for_delivered() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2026-12-02T10:00:00Z".parse().unwrap()));
    let at = clock.utc_now();
    let target = recipient_session();
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("receipts.sqlite"))
            .await
            .unwrap(),
    );
    let confirmed = message_id(1);
    let unconfirmed = message_id(2);
    keep(
        &mut store,
        &target,
        confirmed.clone(),
        wake_body(),
        at,
        InboxOfferExpiry::SystemWithoutExpiry,
    )
    .await;
    keep(
        &mut store,
        &target,
        unconfirmed.clone(),
        wake_body(),
        at,
        InboxOfferExpiry::SystemWithoutExpiry,
    )
    .await;
    store
        .mark_receipt_confirmed(&confirmed, at.timestamp_millis())
        .await
        .unwrap();
    let wake_seen = ReceiptKind::Seen { completed_at: at };
    let wake_refused = ReceiptKind::Refused {
        reason: MessageRefusal::CannotSteer,
    };
    for (id, handoff) in [
        (
            &confirmed,
            WakeHandoff::Seen {
                completed_at: at,
                receipt: HandoffReceiptState::Owed,
            },
        ),
        (
            &unconfirmed,
            WakeHandoff::Refused {
                reason: MessageRefusal::CannotSteer,
                receipt: HandoffReceiptState::Owed,
            },
        ),
    ] {
        assert_eq!(
            store
                .compare_and_set_wake_handoff(id, &target, WakeHandoff::Waiting, handoff, at)
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
    }

    let first_direct = message_id(1_000);
    let direct_body = MessageBody::Direct {
        body: PostText::try_from("a direct message".to_owned()).unwrap(),
        delivery: MessageDelivery::Auto,
        reply_to: None,
    };
    let expiry = InboxOfferExpiry::DirectWithExpiry(at + TimeDelta::minutes(2));
    let later = at + TimeDelta::seconds(1);
    for index in 0..MAX_RECEIPTS {
        let direct = message_id(1_000 + index);
        keep(
            &mut store,
            &target,
            direct.clone(),
            direct_body.clone(),
            later,
            expiry,
        )
        .await;
        store
            .mark_receipt_confirmed(&direct, later.timestamp_millis())
            .await
            .unwrap();
        let change = DirectHandoffChange {
            message_id: direct,
            expected: DirectHandoff::Waiting,
            next: DirectHandoff::Seen {
                completed_at: later,
                receipt: HandoffReceiptState::Owed,
            },
        };
        assert_eq!(
            store
                .compare_and_set_direct_handoffs(&target, &[change], later)
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
        keep(
            &mut store,
            &target,
            message_id(2_000 + index),
            direct_body.clone(),
            later,
            expiry,
        )
        .await;
    }

    let mut client = LinkClient::new(target.machine_id, clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("connection attempt expected")
    };
    let mut pump = ReceiptDelivery::default();
    let mut events = Vec::new();
    let first = pump
        .prepare_frame(&mut store, &mut events, &attempt, later.timestamp_millis())
        .await
        .unwrap()
        .unwrap();
    let sent = first.command(ClockInstant::ZERO);
    let receipts = sent.receipts.receipts();
    assert_eq!(receipts.len(), MAX_RECEIPTS);
    assert!(receipts.contains(&Receipt {
        message_id: confirmed,
        kind: wake_seen,
        target_generation: None,
    }));
    assert!(receipts.contains(&Receipt {
        message_id: first_direct,
        kind: ReceiptKind::Seen {
            completed_at: later
        },
        target_generation: None,
    }));
    assert_eq!(
        receipts
            .iter()
            .filter(|receipt| receipt.message_id == unconfirmed)
            .map(|receipt| receipt.kind.clone())
            .collect::<Vec<_>>(),
        [ReceiptKind::Delivered { arrived_at: at }]
    );
    let result = pump
        .settle_frame(
            &mut store,
            &mut events,
            first,
            Some(&attempt),
            LinkLaneDisposition::Answered {
                accepted_at: clock.monotonic_now(),
                reply: CorrelatedReceiptResults {
                    correlation_id: sent.correlation_id,
                    results: vec![ReceiptResult::Recorded; receipts.len()],
                },
            },
            later.timestamp_millis(),
        )
        .await
        .unwrap();
    assert!(matches!(result, ReceiptFrameOutcome::Confirmed { .. }));
    let next = pump
        .prepare_frame(&mut store, &mut events, &attempt, later.timestamp_millis())
        .await
        .unwrap()
        .unwrap();
    assert!(
        next.command(ClockInstant::ZERO)
            .receipts
            .receipts()
            .contains(&Receipt {
                message_id: unconfirmed,
                kind: wake_refused,
                target_generation: None,
            })
    );
    assert!(events.is_empty(), "{events:?}");
}
