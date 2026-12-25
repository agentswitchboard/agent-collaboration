//! Failure evidence for the cadence journey. Sample at the existing marks only.
use std::{fmt::Write as _, sync::Mutex};

use central_storage::SqlValue;
use router_clock::RuntimeClock;
use switchboard_message_custody::custody_task::CustodyTaskEvent;
use workspace_ids::MessageId;
use workspace_model::Timestamp;

use super::{AfterMark, HandedNotice, JoinedBoardStack, ReceiptSchedule, receipt_offset, step_to};

pub(super) async fn observe_mark(
    stack: &mut JoinedBoardStack,
    handed: &Mutex<Vec<HandedNotice>>,
    mark: i64,
    awaited: AfterMark,
    schedule: ReceiptSchedule,
    events: &mut Vec<CustodyTaskEvent>,
    trace: &mut String,
) {
    let first_event = events.len();
    if matches!(awaited, AfterMark::NothingDue) {
        step_to(
            stack,
            handed,
            mark,
            awaited,
            ReceiptSchedule::WholeMinutesOnly,
        )
        .await;
    } else {
        let at = Timestamp::from_timestamp(mark, 0).unwrap();
        let jitter = receipt_offset(stack, mark);
        writeln!(trace, "{at} {schedule:?} receipt offset {jitter:+} ms").unwrap();
        let mut status = stack.mac.system.status();
        let mut waits = stack.mac.driver_waits.clone();
        let calls = stack.mac.system.central_calls();
        let mut registration = calls.subscribe_registered_link();
        let step = step_to(stack, handed, mark, awaited, schedule);
        tokio::pin!(step);
        // Watches can coalesce changes. Keep the observed order and the physical attempt
        // even when the link is Connected at both ends of a reconnect.
        let mut previous = None;
        let rounds = loop {
            let current = (
                *status.borrow_and_update(),
                *waits.borrow_and_update(),
                calls
                    .registered_link()
                    .map(|link| link.connection().clone()),
                stack.central_has_mac_link(),
            );
            if previous.as_ref() != Some(&current) {
                writeln!(
                    trace,
                    "  Mac (status, driver, registration), Central live = {current:?}"
                )
                .unwrap();
                previous = Some(current);
            }
            tokio::select! {
                biased;
                rounds = &mut step => break rounds,
                Ok(()) = status.changed() => {},
                Ok(()) = waits.changed() => {},
                Ok(()) = registration.changed() => {},
            }
        };
        writeln!(
            trace,
            "  ended={} rounds={rounds} Central live={} Mac={:?} driver={:?} registration={:?} leases={:?} handed={}",
            stack.clock.utc_now(),
            stack.central_has_mac_link(),
            *status.borrow(),
            *waits.borrow(),
            calls.registered_link().map(|link| link.connection().clone()),
            *stack.mac.lease_acquisitions.borrow(),
            handed.lock().unwrap().len()
        )
        .unwrap();
        record_stores(stack, trace).await;
    }
    while let Ok(event) = stack.mac.events.try_recv() {
        events.push(event);
    }
    if !matches!(awaited, AfterMark::NothingDue) {
        let Some(mark_events) = events.get(first_event..) else {
            panic!("custody event history shrank during mark {mark}");
        };
        writeln!(trace, "  custody events={mark_events:?}").unwrap();
    }
}

pub(super) const NOTICE_ROWS: &str = "SELECT message_id, created_at, state, updated_at, delivery_window_ends_at \
     FROM mail_messages WHERE message_kind = 'notice'";

async fn record_stores(stack: &JoinedBoardStack, trace: &mut String) {
    let rows = stack.read_central(NOTICE_ROWS).await;
    let attempts = stack
        .read_central(
            "SELECT machine_kind, subject_key, state, failure_count, last_failure, next_try_at \
         FROM engine_work_attempts WHERE machine_kind IN ('notice_window','system_message_expiry')",
        )
        .await;
    writeln!(
        trace,
        "  Central (id, created, state, updated, expires)={rows:?} attempts={attempts:?}"
    )
    .unwrap();
    let mut inbox = stack.mac_inbox().await;
    for row in &rows {
        if let Some(SqlValue::Text(id)) = row.first()
            && let Ok(message) = id.parse::<MessageId>()
        {
            writeln!(
                trace,
                "  Mac inbox {id}={:?}",
                inbox.receipt_for(&message).await
            )
            .unwrap();
        }
    }
    writeln!(
        trace,
        "  pending receipts={:?} unfinished handoffs={:?}",
        inbox.pending_receipts().await,
        inbox.scan_board_notice_handoffs().await
    )
    .unwrap();
}
