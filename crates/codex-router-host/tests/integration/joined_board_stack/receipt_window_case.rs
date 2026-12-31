//! The same enrolled Mac and M55 journey, with and without its six positive receipt wakes.
use router_clock::ClockNow as _;
use std::sync::Mutex;

use central_link_protocol::ReceiptResult;
use futures_util::FutureExt as _;
use router_clock::RuntimeClock;
use runtime_primitives::SyncTime;
use switchboard_machine_core_store::InboxDecision;
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent, receipt_delivery::ReceiptFrameOutcome,
};
use workspace_ids::MessageId;
use workspace_model::Timestamp;

use super::{
    AfterMark, HandedNotice, JoinedBoardStack, MARKS_PAST_DUE, ReceiptSchedule,
    notice_delivery_trace::{NOTICE_ROWS, observe_mark},
    receipt_offset, run_cadence_case, text,
};

const MACHINE: &str = "01ba60d3-3800-7000-8000-00000000000e";
const OFFSETS_MS: [i64; 6] = [537, 185, 1_049, 233, 121, 2_969];

#[tokio::test]
async fn whole_minutes_skip_six_receipt_wakes_and_the_last_wake_delivers_the_notice() {
    run_cadence_case(
        Some(MACHINE.parse().unwrap()),
        ReceiptSchedule::WholeMinutesOnly,
    )
    .await;
}

#[tokio::test]
async fn the_same_mac_delivers_at_its_scheduled_receipt_wake() {
    run_cadence_case(Some(MACHINE.parse().unwrap()), ReceiptSchedule::IncludeWake).await;
}

pub(super) async fn skip_then_reach_wake(
    stack: &mut JoinedBoardStack,
    handed: &Mutex<Vec<HandedNotice>>,
    due: Timestamp,
    events: &mut Vec<CustodyTaskEvent>,
    trace: &mut String,
) {
    assert_eq!(due, "2030-03-17T18:10:00Z".parse::<Timestamp>().unwrap());
    let mut receipt = stack.hold_next_receipt().await;
    let mut inbox = stack.mac_inbox().await;
    let mut first_id = None;
    let mut mark = due.timestamp();
    for offset in OFFSETS_MS {
        assert_eq!(receipt_offset(stack, mark), offset);
        tokio::select! {
            biased;
            () = receipt.until_held() => panic!("receipt reached Central before the wake at {mark}"),
            () = observe_mark(
                stack, handed, mark, AfterMark::at(mark, due),
                ReceiptSchedule::WholeMinutesOnly, events, trace,
            ) => {}
        }
        assert_eq!(stack.clock.utc_now().timestamp_millis(), mark * 1_000);
        let rows = stack.read_central(NOTICE_ROWS).await;
        let [row] = rows.as_slice() else {
            panic!("expected one queued notice at {mark}: {rows:?}\n{trace}");
        };
        let [id, written_at, state, ..] = row.as_slice() else {
            panic!("incomplete queued notice at {mark}: {row:?}\n{trace}");
        };
        let id = text(id).parse::<MessageId>().unwrap();
        assert_eq!(first_id.get_or_insert_with(|| id.clone()), &id);
        assert_eq!(text(written_at).parse::<Timestamp>().unwrap(), due);
        assert_eq!(text(state), "queued", "{trace}");
        let pending = inbox.pending_receipts().await.unwrap();
        assert!(pending.corrupt_rows.is_empty(), "{pending:?}");
        assert!(
            matches!(pending.healthy.as_slice(), [kept]
            if kept.message_id == id && kept.decision == InboxDecision::Accepted),
            "Mac must already owe the receipt: {pending:?}\n{trace}"
        );
        assert!(
            stack.central_has_mac_link()
                && stack.mac.system.central_calls().registered_link().is_ok(),
            "a disconnected Mac cannot isolate the skipped wake at {mark}\n{trace}"
        );
        let wake = SyncTime::from_unix_millis(mark * 1_000 + offset);
        assert!(
            stack
                .clock
                .has_not_due_check_now(stack.clock.wall_deadline(wake)),
            "the Mac did not arm the expected wake at {wake:?}\n{trace}"
        );
        assert!(
            receipt.until_held().now_or_never().is_none(),
            "early receipt at {mark}\n{trace}"
        );
        mark += 60;
    }

    // Move once, still inside the last minute. Observe the transaction and
    // its confirmed answer before checking the same row through both stores.
    let last = due.timestamp() + MARKS_PAST_DUE * 60;
    assert_eq!(mark - 60, last);
    let wake = SyncTime::from_unix_millis(last * 1_000 + receipt_offset(stack, last));
    let calls = stack.mac.system.central_calls();
    let registered = calls.registered_link().unwrap();
    stack.wait_link_at_rest().await;
    stack.clock.advance_to(wake).unwrap();
    receipt.until_held().await;
    receipt.release();
    loop {
        let event = stack.mac.events.recv().await.unwrap();
        match &event {
            CustodyTaskEvent::Receipt(ReceiptFrameOutcome::Confirmed { results }) => {
                assert_eq!(results.as_slice(), [ReceiptResult::Recorded], "{trace}");
                events.push(event);
                break;
            }
            CustodyTaskEvent::Failed(_) | CustodyTaskEvent::Receipt(_) => {
                panic!("receipt did not settle at the scheduled wake: {event:?}\n{trace}");
            }
            CustodyTaskEvent::Flush(_) | CustodyTaskEvent::Operator(_) => events.push(event),
        }
    }
    assert_eq!(calls.registered_link().unwrap(), registered);
    assert_eq!(stack.clock.utc_now().timestamp_millis(), wake.unix_millis());
    let rows = stack.read_central(NOTICE_ROWS).await;
    let [row] = rows.as_slice() else {
        panic!("expected only the original notice: {rows:?}\n{trace}");
    };
    let [id, _, state, ..] = row.as_slice() else {
        panic!("incomplete delivered notice: {row:?}\n{trace}");
    };
    assert_eq!(text(id), first_id.unwrap().as_str());
    assert_eq!(text(state), "delivered", "{trace}");
    let pending = inbox.pending_receipts().await.unwrap();
    assert!(
        pending.healthy.is_empty() && pending.corrupt_rows.is_empty(),
        "{pending:?}"
    );
}
