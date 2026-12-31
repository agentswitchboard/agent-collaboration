//! T-0231 regression case: holds Central's `Welcome` frame at the due minute (`18:10:00 UTC`)
//! for the deterministic `+537 ms` Mac.
//!
//! - On the unchanged helpers, the test advances the clock by `+537 ms` while `Welcome` is held,
//!   skewing the new connection's `WelcomeClockAnchor` by 537 ms and missing all six receipt
//!   minutes (`18:10`..`18:15`) with `Receipt(RetryPending)` in every minute.
//! - With `wait_link_at_rest`, the clock stays at `18:10:00.000 UTC` until `Welcome` is read and
//!   the link reaches rest, so the anchor is exact and the notice is delivered in the first minute.
use router_clock::ClockNow as _;
use std::sync::{Arc, Mutex};

use collaboration_client::{
    switchboard_coordination_ports::notice_tools::{NoticeCadence, NoticeCadenceSetArguments},
    switchboard_workspace_ports::link_tool_result::LinkToolResult,
};
use router_clock::RuntimeClock;
use runtime_primitives::SyncTime;
use serde_json::json;
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent, handover_notice::ManagedNoticePort,
};
use switchboard_message_system::test_support::{DriverWait, EPOCH};
use workspace_model::Timestamp;

use super::{
    ACTORS, AUTHOR, AfterMark, CentralNotice, JoinedBoardStack, MARKS_PAST_DUE, NEIGHBOUR,
    NOTHING_DUE_ROUNDS, ReadySession, ReceiptSchedule, YIELDS_PER_ROUND, central_notices,
    delivered, due_after, handed_and_settled, notice_delivery_trace::observe_mark, receipt_offset,
    request, session, text,
};
use crate::joined_board_stack::stack_fixture::move_clock;

const CASE: u8 = 0x51;
const MACHINE: &str = "01ba60d3-3800-7000-8000-00000000000e";

#[tokio::test]
async fn reconnecting_at_the_due_minute_while_welcome_is_held_delivers_in_the_first_minute() {
    let mut handed_store = None;
    let mut stack = JoinedBoardStack::start_at(
        CASE,
        EPOCH.parse().unwrap(),
        Some(MACHINE.parse().unwrap()),
        |clock| {
            let handed = Arc::new(Mutex::new(Vec::new()));
            handed_store = Some(handed.clone());
            Some(Arc::new(ReadySession { clock, handed }) as Arc<dyn ManagedNoticePort>)
        },
    )
    .await;
    let handed = handed_store.unwrap();
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();

    let cadence = stack
        .client
        .notice_cadence_set(NoticeCadenceSetArguments {
            caller_session_id: session(AUTHOR),
            cadence: NoticeCadence::M55,
            request_id: Some(request(CASE, 5)),
        })
        .await
        .unwrap();
    assert!(cadence.result.succeeded(), "{cadence:?}");
    let joined = stack
        .client
        .thread_join(
            serde_json::from_value(json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
                "threadId":thread,"role":"participant","requestId":request(CASE, 6)}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(joined.result.succeeded(), "{joined:?}");

    stack.restart_central().await;
    let posted = stack
        .client
        .thread_post(
            serde_json::from_value(json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
                "threadId":thread,"body":"Release notes are up","addressees":[],
                "requestId":request(CASE, 7)}))
            .unwrap(),
        )
        .await
        .unwrap();
    let LinkToolResult::InOutbox { flush_at, .. } = posted.result else {
        panic!("the neighbour's post was not kept in the outbox: {posted:?}");
    };
    let landed = stack
        .flush_until_answered(SyncTime::from_unix_millis(flush_at.timestamp_millis()))
        .await;
    assert_eq!(landed.answered.len(), 1, "{landed:?}");

    let landed_at = stack.clock.utc_now();
    let chosen = due_after(landed_at, NoticeCadence::M55);
    assert_eq!(chosen, "2030-03-17T18:10:00Z".parse::<Timestamp>().unwrap());
    assert_eq!(receipt_offset(&stack, chosen.timestamp()), 537);

    let mut mark = (landed_at.timestamp() / 60 + 1) * 60;
    let mut events = Vec::new();
    let mut trace = String::new();
    while mark < chosen.timestamp() {
        observe_mark(
            &mut stack,
            &handed,
            mark,
            AfterMark::NothingDue,
            ReceiptSchedule::IncludeWake,
            &mut events,
            &mut trace,
        )
        .await;
        mark += 60;
    }

    // Ensure the link is live before interrupting at 18:09 so the fresh redial backoff falls
    // strictly inside (18:09, 18:10] and fires when the clock enters the due minute 18:10:00.
    let mut waits = stack.mac.driver_waits.clone();
    let chosen_deadline = stack
        .clock
        .wall_deadline(SyncTime::from_unix_millis(chosen.timestamp_millis()));
    loop {
        let wait = *waits.borrow_and_update();
        match wait {
            DriverWait::Idle if stack.mac.system.central_calls().registered_link().is_ok() => break,
            DriverWait::SocketlessRetry { until }
                if until > stack.clock.monotonic_now() && until < chosen_deadline =>
            {
                stack.renew_mac_credential().await;
                move_clock(&stack.clock, until);
            }
            DriverWait::Busy
            | DriverWait::Idle
            | DriverWait::SocketlessRetry { .. }
            | DriverWait::RegistrationRetry { .. } => {
                waits.changed().await.unwrap();
            }
        }
    }
    stack.interrupt_central().await;
    let retry = *waits
        .wait_for(|wait| {
            matches!(wait, DriverWait::SocketlessRetry { until } if *until > stack.clock.monotonic_now())
        })
        .await
        .unwrap();
    let DriverWait::SocketlessRetry { until } = retry else {
        panic!("expected SocketlessRetry after interrupt, got {retry:?}");
    };
    assert!(
        until <= chosen_deadline,
        "redial backoff {until:?} must fall at or before {chosen}"
    );
    stack.resume_central().await;
    let mut welcome_hold = Some(stack.hold_next_welcome().await);

    let mut clock_while_welcome_held = None;
    let mut delivered_at_mark = None;
    while mark <= chosen.timestamp() + MARKS_PAST_DUE * 60 {
        if mark == chosen.timestamp()
            && let Some(mut hold) = welcome_hold.take()
        {
            let clock_for_releaser = stack.clock.clone();
            let (_, held_at) = tokio::join!(
                observe_mark(
                    &mut stack,
                    &handed,
                    mark,
                    AfterMark::at(mark, chosen),
                    ReceiptSchedule::IncludeWake,
                    &mut events,
                    &mut trace,
                ),
                async {
                    hold.until_held().await;
                    for _ in 0..NOTHING_DUE_ROUNDS {
                        for _ in 0..YIELDS_PER_ROUND {
                            tokio::task::yield_now().await;
                        }
                    }
                    let at = clock_for_releaser.utc_now();
                    hold.release();
                    at
                }
            );
            clock_while_welcome_held = Some(held_at);
        } else {
            observe_mark(
                &mut stack,
                &handed,
                mark,
                AfterMark::at(mark, chosen),
                ReceiptSchedule::IncludeWake,
                &mut events,
                &mut trace,
            )
            .await;
        }
        if delivered_at_mark.is_none() && delivered(&stack).await {
            delivered_at_mark = Some(mark);
        }
        if delivered(&stack).await && handed_and_settled(&stack, &handed).await {
            break;
        }
        mark += 60;
    }

    let notices = central_notices(&stack).await;
    let handed = handed.lock().unwrap().clone();
    let unfinished_on_this_mac = stack
        .mac_inbox()
        .await
        .scan_board_notice_handoffs()
        .await
        .unwrap();
    let author_actor = stack
        .read_central(ACTORS)
        .await
        .iter()
        .find_map(|row| {
            let [actor_id, identity] = row.as_slice() else {
                panic!("Central answered {row:?} for an actor");
            };
            text(identity)
                .contains(&format!("\"sessionId\":\"{AUTHOR}\""))
                .then(|| text(actor_id).to_owned())
        })
        .unwrap();

    assert_eq!(
        notices,
        [CentralNotice {
            recipient: author_actor,
            written_at: chosen,
            state: "delivered".to_owned(),
        }],
        "holding Welcome across +537 ms must not lose the receipt\n{trace}"
    );
    assert_eq!(
        clock_while_welcome_held,
        Some(chosen),
        "clock must not move while Welcome is held\n{trace}"
    );
    assert_eq!(
        delivered_at_mark,
        Some(chosen.timestamp()),
        "notice must be delivered in the first minute ({chosen})\n{trace}"
    );
    assert_eq!(handed.len(), 1, "{handed:?}\n{trace}");
    assert!(
        unfinished_on_this_mac.corrupt_rows.is_empty() && unfinished_on_this_mac.healthy.is_empty(),
        "{unfinished_on_this_mac:?}\n{trace}"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, CustodyTaskEvent::Failed(_))),
        "{events:?}"
    );
    stack.close().await;
}
