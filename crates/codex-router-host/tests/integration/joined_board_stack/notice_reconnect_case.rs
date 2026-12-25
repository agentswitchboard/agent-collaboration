//! Pin a failed first offer at the due instant, independent of heartbeat loss under load.
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use router_clock::RuntimeClock;
use runtime_primitives::SyncTime;
use serde_json::json;
use switchboard_machine_core_store::InboxDecision;
use switchboard_message_custody::flush_clock::{FlushJitter, MachineFlushJitter};
use switchboard_message_system::test_support::DriverWait;
use workspace_ids::MessageId;
use workspace_model::Timestamp;

use super::{
    JoinedBoardStack, MAX_ROUNDS, NEIGHBOUR, ReadySession, YIELDS_PER_ROUND,
    notice_delivery_trace::NOTICE_ROWS, request, text,
};
use crate::joined_board_stack::stack_fixture::move_clock;

const CASE: u8 = 0x50;

#[tokio::test]
async fn a_board_notice_lost_at_the_first_write_is_delivered_on_the_replacement_link() {
    // Arrange one join in the author's default 15-minute window. Leave room for
    // Central's 30-second batch spacing and finish the first ping before the alarm.
    let due: Timestamp = "2030-03-17T18:00:00Z".parse().unwrap();
    let stack =
        JoinedBoardStack::start_at(CASE, due - chrono::TimeDelta::seconds(35), None, |clock| {
            Some(Arc::new(ReadySession {
                clock,
                handed: Arc::new(Mutex::new(Vec::new())),
            }))
        })
        .await;
    let joined = stack
        .client
        .thread_join(
            serde_json::from_value(json!({
                "callerSessionId": NEIGHBOUR, "workspaceId": stack.workspace,
                "threadId": stack.thread, "role": "participant", "requestId": request(CASE, 5)
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(joined.result.succeeded(), "{joined:?}");
    let windows = stack
        .read_central("SELECT due_at FROM mail_notification_windows")
        .await;
    let [window] = windows.as_slice() else {
        panic!("the join should open one notice window: {windows:?}");
    };
    assert_eq!(text(&window[0]).parse::<Timestamp>().unwrap(), due);
    let mut waits = stack.mac.driver_waits.clone();
    drop(
        waits
            .wait_for(|wait| *wait == DriverWait::Idle)
            .await
            .unwrap(),
    );
    stack.clock.advance(Duration::from_secs(20)).unwrap();
    waits.changed().await.unwrap();
    drop(
        waits
            .wait_for(|wait| *wait == DriverWait::Idle)
            .await
            .unwrap(),
    );
    let calls = stack.mac.system.central_calls();
    let original = calls.registered_link().unwrap();
    assert!(stack.central_has_mac_link());

    // Act at the actual live write. No time passes between the failure and
    // observing the retained row, so the Mac cannot already have redialled.
    let cut = stack
        .cut_mail_offer_at(SyncTime::from_unix_millis(due.timestamp_millis()))
        .await;
    let queued = stack.read_central(NOTICE_ROWS).await;
    let [row] = queued.as_slice() else {
        panic!("expected one queued board notice at the cut: {queued:?}");
    };
    let id = text(&row[0]).parse::<MessageId>().unwrap();
    assert_eq!(text(&row[1]).parse::<Timestamp>().unwrap(), due);
    assert_eq!(text(&row[2]), "queued");
    cut.release();
    let retry = *waits
        .wait_for(|wait| matches!(wait, DriverWait::SocketlessRetry { .. }))
        .await
        .unwrap();
    let DriverWait::SocketlessRetry { until } = retry else {
        panic!("expected a redial backoff, got {retry:?}");
    };
    let mut inbox = stack.mac_inbox().await;
    let before = inbox.receipt_for(&id).await.unwrap();
    assert!(
        before.corrupt_rows.is_empty() && before.healthy.is_none(),
        "{before:?}"
    );
    // Reconnect outside the due minute's ±3 s send window. Otherwise a receipt
    // can already be in flight when we move to the next minute's jittered wake.
    let past_window = stack.clock.monotonic_now().after(Duration::from_secs(4));
    move_clock(&stack.clock, until.max(past_window));
    let replacement = calls
        .next_registered_link(Some(&original))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(replacement.connection(), original.connection());
    assert!(stack.central_has_mac_link());

    // Assert that Welcome actually brought back this ID before advancing to
    // a receipt wake. The new connection's Welcome and observation share one instant.
    for round in 1..=MAX_ROUNDS {
        let decision = inbox.receipt_for(&id).await.unwrap();
        assert!(decision.corrupt_rows.is_empty(), "{decision:?}");
        if let Some(kept) = decision.healthy {
            assert_eq!(kept.decision, InboxDecision::Accepted);
            break;
        }
        assert!(round < MAX_ROUNDS, "Welcome did not re-offer {id}");
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
    }
    drop(inbox);
    let mark = SyncTime::from_unix_millis(due.timestamp_millis() + 60_000);
    let jitter = MachineFlushJitter::new(&stack.author.address().machine_id).jitter_millis(mark);
    stack
        .clock
        .advance_to(SyncTime::from_unix_millis(mark.unix_millis() + jitter))
        .unwrap();
    for _ in 0..MAX_ROUNDS {
        let rows = stack.read_central(NOTICE_ROWS).await;
        if let [delivered] = rows.as_slice()
            && text(&delivered[2]) == "delivered"
        {
            assert_eq!(text(&delivered[0]), id.as_str());
            assert_eq!(text(&delivered[1]).parse::<Timestamp>().unwrap(), due);
            assert_eq!(calls.registered_link().unwrap(), replacement);
            stack.close().await;
            return;
        }
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
    }
    panic!(
        "Central never recorded delivery of {id}: {:?}",
        stack.read_central(NOTICE_ROWS).await
    );
}
