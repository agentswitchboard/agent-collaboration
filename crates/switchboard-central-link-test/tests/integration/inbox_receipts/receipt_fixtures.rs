//! Invented inbox rows. Keep the raw columns for byte-level checks after settlement.
#![expect(clippy::unwrap_used, reason = "Invalid fixtures must fail their case.")]

use std::sync::Arc;

use central_link_client::{ClientAction, ConnectionAttempt, LinkClient};
use router_clock::ManualClock;
use serde_json::{Value, json};
pub(super) use switchboard_machine_core_store::inbox_fixture::StoredRow;
use switchboard_machine_core_store::{InboxStore, MachineLocalStore};
use workspace_ids::MessageId;
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageDelivery, MessageRecord},
};

use crate::custody_journey::{board_notice_body, recipient_session};

pub(super) async fn open_inbox(path: &std::path::Path) -> InboxStore {
    InboxStore::new(MachineLocalStore::open(path).await.unwrap())
}

pub(super) const NOW: i64 = 1_763_380_800_000;

pub(super) fn at(ms: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(ms).unwrap()
}

pub(super) fn connection() -> ConnectionAttempt {
    let mut client = LinkClient::new(
        recipient_session().machine_id,
        Arc::new(ManualClock::new(at(NOW))),
    );
    client
        .poll_time()
        .and_then(|action| match action {
            ClientAction::Connect { attempt } => Some(attempt),
            _ => None,
        })
        .unwrap()
}

pub(super) fn key(n: usize) -> MessageId {
    format!("019f0000-0000-7000-8000-{n:012x}").parse().unwrap()
}

pub(super) fn direct() -> MessageBody {
    MessageBody::Direct {
        body: "Please check the sample build. "
            .repeat(44)
            .try_into()
            .unwrap(),
        delivery: MessageDelivery::Auto,
        reply_to: None,
    }
}

pub(super) fn wake() -> MessageBody {
    MessageBody::Wake {
        wake_id: key(900).as_str().parse().unwrap(),
        text: "Resume the example task. ".repeat(52).try_into().unwrap(),
        delivery: None,
        generation_guard: None,
    }
}

pub(super) fn notice() -> MessageBody {
    let mut body = board_notice_body();
    if let MessageBody::Notice { items } = &mut body {
        let first = items.first().unwrap().clone();
        items.resize(5, first);
    }
    body
}

pub(super) fn seen(kind: &str, receipt: &str) -> Value {
    seen_at(kind, receipt, NOW)
}

pub(super) fn seen_at(kind: &str, receipt: &str, now: i64) -> Value {
    json!({"kind":kind, "state":{"kind":"seen", "completedAt":at(now-1), "receipt":{"kind":receipt}}})
}

pub(super) fn writing(kind: &str) -> Value {
    json!({"kind":kind, "state":{"kind":"writing","attempt":key(501)}})
}

pub(super) fn stored_row(
    n: usize,
    body: MessageBody,
    handoff: Value,
    confirmed: bool,
) -> StoredRow {
    stored_row_at(n, body, handoff, confirmed, recipient_session(), NOW)
}

pub(super) fn stored_row_at(
    n: usize,
    body: MessageBody,
    handoff: Value,
    confirmed: bool,
    target: workspace_ids::SessionRef,
    now: i64,
) -> StoredRow {
    let direct = matches!(body, MessageBody::Direct { .. });
    let message = MessageRecord::queued_central(key(n), target, body, at(now - 1000));
    let state = json!({
        "family":if direct { "direct" } else { "system" },
        "decision":{"kind":"accepted"},
        "receipt":{"kind":if confirmed { "confirmed" } else { "pending" }},
        "handoff":handoff,
    });
    StoredRow {
        id: key(n).to_string(),
        message: Some(serde_json::to_string(&message).unwrap()),
        state: state.to_string(),
        created: now - 1000,
        updated: now - 1,
        expiry: direct.then_some(now + 60_000),
    }
}
