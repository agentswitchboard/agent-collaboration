//! Reads, waits and clock moves the first-message journeys share.

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::ReceiptResult;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{DirectHandoff, DirectHandoffRow, InboxStore};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::next_mark_after,
    handover_notice::ClaimedNotice,
    receipt_delivery::ReceiptFrameOutcome,
};
use switchboard_message_system::{
    MessageFront,
    test_support::{
        AdmittedLocalSession, EnrolledFixtureMac, MessageInboxPage, MessageInboxRead,
        MessageToolResult, MessageUnitPort, MessageWriteStatus, message_inbox_text,
        message_status_text,
    },
};
use tokio::sync::mpsc;
use workspace_ids::{MessageId, RequestId};

use super::MESSAGE_TEXT;
use crate::custody_journey::next_receipt;

pub(super) async fn read_inbox_page(
    front: &MessageFront,
    recipient: &AdmittedLocalSession,
) -> MessageInboxPage {
    front
        .read_inbox(recipient, MessageInboxRead::from_arguments(None).unwrap())
        .await
        .unwrap()
}

pub(super) async fn read_inbox_once(
    front: &MessageFront,
    recipient: &AdmittedLocalSession,
    message_id: &MessageId,
) {
    let shown = read_inbox_page(front, recipient).await;
    assert_inbox_words(&shown, message_id);
}

pub(super) async fn assert_sender_words(
    front: &MessageFront,
    sender: &AdmittedLocalSession,
    request: &RequestId,
    message: &MessageId,
    delivery_words: &str,
) {
    let status = front.request_status(sender, request.clone()).await.unwrap();
    assert!(
        matches!(&status, MessageWriteStatus::Answered { message_id, .. } if message_id == message)
    );
    assert_eq!(
        message_status_text(&MessageToolResult::Returned(status)),
        format!("Accepted by central. Message id {message}.\n{delivery_words}")
    );
}

pub(super) fn assert_inbox_words(page: &MessageInboxPage, message: &MessageId) {
    let [shown] = page.messages.as_slice() else {
        panic!("expected one message in B's inbox: {:?}", page.messages);
    };
    assert_eq!(&shown.message_id, message);
    assert_eq!(
        message_inbox_text(&MessageToolResult::Returned(page.clone())),
        format!(
            "{} · {message}\n{MESSAGE_TEXT}",
            shown.created_at.to_rfc3339(),
        )
    );
}

pub(super) async fn handoff_row(
    inbox: &mut InboxStore,
    message: &MessageId,
) -> Option<DirectHandoffRow> {
    let scan = inbox.scan_direct_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty());
    scan.healthy
        .into_iter()
        .find(|row| &row.message_id == message)
}

pub(super) async fn observe_handoff(
    inbox: &mut InboxStore,
    message: &MessageId,
    wanted: impl Fn(DirectHandoff) -> bool,
) {
    // The durable row is read through an independent SQLite connection. Its commit watch
    // belongs to that connection, so each asynchronous read checks the shared database instead.
    loop {
        if handoff_row(inbox, message)
            .await
            .is_some_and(|row| wanted(row.handoff))
        {
            return;
        }
    }
}

pub(crate) fn move_clock(clock: &ManualClock, deadline: ClockInstant) {
    clock
        .advance(deadline.saturating_duration_since(clock.monotonic_now()))
        .unwrap();
}

pub(super) async fn assert_quiet_notice_mark(
    clock: &ManualClock,
    written: &mut mpsc::UnboundedReceiver<ClaimedNotice>,
) -> SyncTime {
    let mark = next_mark_after(clock.now());
    move_clock(clock, clock.wall_deadline(mark));
    let following_wake = clock.wall_deadline(next_mark_after(mark));
    tokio::select! {
        biased;
        notice = written.recv() => panic!("a settled notice reached the writer: {}", notice.unwrap().text()),
        () = clock.not_due_check_now(following_wake) => {}
    }
    mark
}

pub(super) async fn run_receipt_turn(
    clock: &ManualClock,
    anchor: WelcomeClockAnchor,
    mac: &EnrolledFixtureMac,
    mark: SyncTime,
    events: &mut mpsc::UnboundedReceiver<CustodyTaskEvent>,
) {
    let jitter = MachineFlushJitter::new(&mac.address.machine_id);
    move_clock(
        clock,
        wake_for_mark(anchor, mark, jitter.jitter_millis(mark)),
    );
    let following_mark = next_mark_after(mark);
    let following_wake =
        wake_for_mark(anchor, following_mark, jitter.jitter_millis(following_mark));
    let last_mark = next_mark_after(following_mark);
    let last_wake = wake_for_mark(anchor, last_mark, jitter.jitter_millis(last_mark));
    // Keep or Seen may land on either side of B's receipt wake. Wait for the current
    // answer or for B to arm the following mark before moving past the open window.
    // If B arms the mark after that with no answer, the owed receipt was never sent.
    let outcome = tokio::select! {
        biased;
        outcome = next_receipt(events) => outcome,
        () = clock.not_due_check_now(following_wake) => {
            move_clock(clock, following_wake);
            tokio::select! {
                biased;
                outcome = next_receipt(events) => outcome,
                () = clock.not_due_check_now(last_wake) => {
                    panic!("no receipt frame was confirmed on the two receipt marks after {mark:?}")
                }
            }
        }
    };
    assert_eq!(
        outcome,
        ReceiptFrameOutcome::Confirmed {
            results: vec![ReceiptResult::Recorded]
        }
    );
}

pub(super) async fn close_before_inbox_read(
    central: &collaboration_central_tokio::test_support::MachineLinkFixture,
    system: &switchboard_message_system::MessageSystem,
    recipient: &AdmittedLocalSession,
    inbox: &mut InboxStore,
    message_id: &MessageId,
    reopen: bool,
) {
    use central_link_protocol::session_lifecycle_rpc::{CloseSessionRpc, ReopenSessionRpc};
    use switchboard_message_system::CentralWorkOutcome;

    let calls = system.central_calls();
    let proof =
        crate::registered_session_fixture::registered_fixture_session(central, recipient.address())
            .await;
    let request = serde_json::json!({
        "caller": {"kind":"routerOperator"},
        "target": {"kind":"centralId", "sessionId":proof.central_session_id,
                   "attachmentGeneration":central_link_protocol::AttachmentGeneration::INITIAL}
    });
    let deadline = central
        .clock
        .wall_deadline(next_mark_after(central.clock.now()));
    let CentralWorkOutcome::Answered(closed) = calls
        .call::<CloseSessionRpc>(
            central.organization_id.clone(),
            serde_json::from_value(request.clone()).unwrap(),
            deadline,
        )
        .await
    else {
        panic!("Central did not answer Close")
    };
    assert_eq!(
        serde_json::to_value(closed).unwrap().get("result"),
        Some(&serde_json::json!("closed"))
    );
    calls
        .stop_waiting_notices_for_closed_session(recipient.address())
        .await
        .unwrap();
    assert_eq!(
        handoff_row(inbox, message_id).await.unwrap().handoff,
        DirectHandoff::NotSeen {
            reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed)
        }
    );
    if reopen {
        let CentralWorkOutcome::Answered(reopened) = calls
            .call::<ReopenSessionRpc>(
                central.organization_id.clone(),
                serde_json::from_value(request).unwrap(),
                deadline,
            )
            .await
        else {
            panic!("Central did not answer Reopen")
        };
        assert_eq!(
            serde_json::to_value(reopened).unwrap().get("result"),
            Some(&serde_json::json!("reopened"))
        );
    }
}
