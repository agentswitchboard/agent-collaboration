//! notices/DEL-01 V1 end to end across the joined stack. A session sets its notice cadence
//! through the coordination endpoint with the CLI's own client. Real Tokio Central keeps it across
//! a full restart of its host from the SQLite files on disk and writes the session's board notice
//! at that cadence's due time, not the default's. Central offers the notice over the live machine link; this Mac keeps it, Central
//! records its Delivered receipt, and this Mac hands it to the ready session.
use std::sync::{Arc, Mutex};

use central_storage::SqlValue;
use collaboration_client::{
    central_tool_port::{CentralMailAnswer, CentralMailResult, ReplyPayload},
    switchboard_coordination_ports::notice_tools::{NoticeCadence, NoticeCadenceSetArguments},
    switchboard_workspace_ports::link_tool_result::LinkToolResult,
};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use serde_json::json;
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter},
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
};
use switchboard_message_system::test_support::EPOCH;
use workspace_ids::SessionRef;
use workspace_model::Timestamp;

use super::stack_fixture::{AUTHOR, JoinedBoardStack, NEIGHBOUR, request, session};

#[path = "notice_delivery_trace.rs"]
mod notice_delivery_trace;
#[path = "notice_reconnect_case.rs"]
mod notice_reconnect_case;
#[path = "notice_welcome_anchor_case.rs"]
mod notice_welcome_anchor_case;
#[path = "receipt_window_case.rs"]
mod receipt_window_case;

const CASE: u8 = 0x4e;
const BOARD_NOTICES: &str =
    "SELECT recipient_actor, created_at, state FROM mail_messages WHERE message_kind = 'notice'";
pub(super) const ACTORS: &str = collaboration_central_conformance::canonical_actor_readback!(
    "SELECT actor_identity_id, identity FROM canonical_actors"
);
/// Minute marks past the chosen due time before the journey has stalled.
const MARKS_PAST_DUE: i64 = 5;

/// One notice the ready session was handed: its session, its text and when it took it.
#[derive(Clone, Debug)]
pub(super) struct HandedNotice {
    pub(super) session: String,
    pub(super) text: String,
    pub(super) taken_at: Timestamp,
}

/// The author's ready managed session: it takes every notice offered to it.
struct ReadySession {
    clock: Arc<ManualClock>,
    handed: Arc<Mutex<Vec<HandedNotice>>>,
}

pub(super) struct ReadyRun {
    pub(super) clock: Arc<ManualClock>,
    pub(super) handed: Arc<Mutex<Vec<HandedNotice>>>,
}

impl ManagedNoticePort for ReadySession {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let ready = (target.session_id.as_str() == AUTHOR).then(|| {
            Box::new(ReadyRun {
                clock: self.clock.clone(),
                handed: self.handed.clone(),
            }) as Box<dyn ManagedNoticeRun>
        });
        Box::pin(async move { ready.ok_or(NoticeDeferred::NotOpen) })
    }
}

impl ManagedNoticeRun for ReadyRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        let taken_at = self.clock.utc_now();
        notice.while_live(|| {
            self.handed.lock().unwrap().push(HandedNotice {
                session: notice.target().session_id.as_str().to_owned(),
                text: notice.text(),
                taken_at,
            });
        });
        Box::pin(async move { NoticeWriteOutcome::Written { taken_at } })
    }
}

/// The first instant strictly after `at` on the epoch grid of `cadence`, as Central computes a
/// board notice's due time.
pub(super) fn due_after(at: Timestamp, cadence: NoticeCadence) -> Timestamp {
    let step = i64::from(cadence.seconds());
    Timestamp::from_timestamp((at.timestamp().div_euclid(step) + 1) * step, 0).unwrap()
}

pub(super) fn text(value: &SqlValue) -> &str {
    let SqlValue::Text(text) = value else {
        panic!("Central stored {value:?} where text belongs");
    };
    text
}

/// One board notice in Central: its recipient actor, when Central wrote it, and its state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CentralNotice {
    pub(super) recipient: String,
    pub(super) written_at: Timestamp,
    pub(super) state: String,
}

pub(super) async fn central_notices(stack: &JoinedBoardStack) -> Vec<CentralNotice> {
    stack
        .read_central(BOARD_NOTICES)
        .await
        .iter()
        .map(|row| {
            let [recipient, written_at, state] = row.as_slice() else {
                panic!("Central answered {row:?} for a board notice");
            };
            CentralNotice {
                recipient: text(recipient).to_owned(),
                written_at: text(written_at).parse().unwrap(),
                state: text(state).to_owned(),
            }
        })
        .collect()
}

/// What the journey waits to see after the shared clock reaches a mark.
#[derive(Clone, Copy, Debug)]
enum AfterMark {
    /// Nothing is due before the chosen time: each side only gets the chance to run its timers,
    /// and a notice written early would show at the default's check.
    NothingDue,
    /// Central writes the notice and records this Mac's Delivered receipt.
    Delivered,
    /// This Mac hands the delivered notice to the ready session.
    Handed,
}

impl AfterMark {
    fn at(mark: i64, chosen: Timestamp) -> Self {
        match mark.cmp(&chosen.timestamp()) {
            std::cmp::Ordering::Less => Self::NothingDue,
            std::cmp::Ordering::Equal => Self::Delivered,
            std::cmp::Ordering::Greater => Self::Handed,
        }
    }
}

/// Yields between two reads of the journey's progress.
pub(super) const YIELDS_PER_ROUND: usize = 50;
/// Rounds a mark with nothing due is given: the 2,000 yields the default's check relies on.
pub(super) const NOTHING_DUE_ROUNDS: usize = 40;
/// A generous bound on the rounds a mark waits for what it made due; past it the journey goes
/// on to the next mark and the final assertions say what never happened.
pub(super) const MAX_ROUNDS: usize = 2_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReceiptSchedule {
    WholeMinutesOnly,
    IncludeWake,
}

pub(super) fn receipt_offset(stack: &JoinedBoardStack, mark: i64) -> i64 {
    MachineFlushJitter::new(&stack.author.address().machine_id)
        .jitter_millis(SyncTime::from_unix_millis(mark * 1_000))
}

/// Central fires and handover runs on whole minutes. Keep that instant even
/// when the receipt wake precedes it. Both instants share the mark's round budget.
pub(super) async fn begin_notice_minute(
    stack: &JoinedBoardStack,
    mark: i64,
    schedule: ReceiptSchedule,
) -> (usize, Option<SyncTime>) {
    stack.renew_mac_credential().await;
    let minute = SyncTime::from_unix_millis(mark * 1_000);
    let offset = match schedule {
        ReceiptSchedule::WholeMinutesOnly => 0,
        ReceiptSchedule::IncludeWake => receipt_offset(stack, mark),
    };
    let wake = SyncTime::from_unix_millis(minute.unix_millis() + offset);
    let mut first_round = 1;
    if offset < 0 {
        stack.wait_link_at_rest().await;
        stack
            .wait_until_receipt_wake_armed(wake, MAX_ROUNDS, YIELDS_PER_ROUND)
            .await;
        stack.clock.advance_to(wake).unwrap();
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
        first_round += 1;
    }
    stack.wait_link_at_rest().await;
    stack.clock.advance_to(minute).unwrap();
    (first_round, (offset > 0).then_some(wake))
}

pub(super) async fn delivered(stack: &JoinedBoardStack) -> bool {
    central_notices(stack)
        .await
        .iter()
        .any(|notice| notice.state == "delivered")
}

/// The session took the notice and this Mac committed that settlement: no board notice is
/// left waiting or being written in its store. The writer reports the handover before the
/// settlement commits, so the session's record alone is not enough.
async fn handed_and_settled(stack: &JoinedBoardStack, handed: &Mutex<Vec<HandedNotice>>) -> bool {
    if handed.lock().unwrap().is_empty() {
        return false;
    }
    let unfinished = stack
        .mac_inbox()
        .await
        .scan_board_notice_handoffs()
        .await
        .unwrap();
    unfinished.healthy.is_empty() && unfinished.corrupt_rows.is_empty()
}

/// Renews this Mac's bearer, moves the shared clock to the minute `mark`, then lets Central and
/// this Mac run until they show what the mark made due or exhaust the round budget.
async fn step_to(
    stack: &JoinedBoardStack,
    handed: &Mutex<Vec<HandedNotice>>,
    mark: i64,
    awaited: AfterMark,
    schedule: ReceiptSchedule,
) -> usize {
    let (first_round, mut later_wake) = begin_notice_minute(stack, mark, schedule).await;
    for round in first_round..=MAX_ROUNDS {
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
        let shown = match awaited {
            AfterMark::NothingDue => round >= NOTHING_DUE_ROUNDS,
            AfterMark::Delivered => delivered(stack).await,
            AfterMark::Handed => handed_and_settled(stack, handed).await && delivered(stack).await,
        };
        if shown {
            return round;
        }
        // Keep time fixed at the chosen cadence until the write is observable and the link is at
        // rest. When connected on a Delivered mark, let Central's offer land before moving to the
        // receipt wake so the armed-wake check verifies the live connection's anchor immediately.
        if let Some(wake) = later_wake
            && (matches!(awaited, AfterMark::Handed) || !central_notices(stack).await.is_empty())
        {
            stack.wait_link_at_rest().await;
            let waiting_for_offer = matches!(awaited, AfterMark::Delivered)
                && stack.mac.system.central_calls().registered_link().is_ok()
                && round < MAX_ROUNDS / 2
                && stack
                    .mac_inbox()
                    .await
                    .pending_receipts()
                    .await
                    .unwrap()
                    .healthy
                    .is_empty();
            if !waiting_for_offer {
                stack
                    .wait_until_receipt_wake_armed(wake, MAX_ROUNDS, YIELDS_PER_ROUND)
                    .await;
                stack.wait_link_at_rest().await;
                stack.clock.advance_to(wake).unwrap();
                later_wake = None;
            }
        }
    }
    MAX_ROUNDS
}

#[tokio::test]
async fn a_session_s_board_notice_comes_at_its_cadence_and_is_handed_to_it() {
    run_cadence_case(None, ReceiptSchedule::IncludeWake).await;
}

async fn run_cadence_case(machine: Option<workspace_ids::MachineId>, schedule: ReceiptSchedule) {
    // Arrange: the author's session is ready for notices.
    let mut handed_store = None;
    let mut stack = JoinedBoardStack::start_at(CASE, EPOCH.parse().unwrap(), machine, |clock| {
        let handed = Arc::new(Mutex::new(Vec::new()));
        handed_store = Some(handed.clone());
        Some(Arc::new(ReadySession { clock, handed }) as Arc<dyn ManagedNoticePort>)
    })
    .await;
    let handed = handed_store.unwrap();
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();

    // Act: the author chooses notices every 55 minutes; the neighbour joins the thread.
    let cadence = stack
        .client
        .notice_cadence_set(NoticeCadenceSetArguments {
            caller_session_id: session(AUTHOR),
            cadence: NoticeCadence::M55,
            request_id: Some(request(CASE, 5)),
        })
        .await
        .unwrap();
    let joined = stack
        .client
        .thread_join(
            serde_json::from_value(json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
                "threadId":thread,"role":"participant","requestId":request(CASE, 6)}))
            .unwrap(),
        )
        .await
        .unwrap();
    // Central restarts from disk: nothing it held in memory survives, so the cadence it applies
    // later can only come from its store. The Mac's link is cut, and the neighbour's post waits
    // in the outbox while the Mac redials.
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
    let landed_at = stack.clock.utc_now();
    let chosen = due_after(landed_at, NoticeCadence::M55);
    let default = due_after(landed_at, NoticeCadence::M15);
    // Step the shared clock a minute at a time past the default's due time, then past the
    // chosen one, until Central has recorded this Mac's Delivered receipt.
    let mut mark = (landed_at.timestamp() / 60 + 1) * 60;
    let mut at_default = None;
    let mut events = Vec::new();
    let mut trace = String::new();
    while mark <= chosen.timestamp() + MARKS_PAST_DUE * 60 {
        if mark == chosen.timestamp() && schedule == ReceiptSchedule::WholeMinutesOnly {
            receipt_window_case::skip_then_reach_wake(
                &mut stack,
                &handed,
                chosen,
                &mut events,
                &mut trace,
            )
            .await;
            break;
        }
        notice_delivery_trace::observe_mark(
            &mut stack,
            &handed,
            mark,
            AfterMark::at(mark, chosen),
            schedule,
            &mut events,
            &mut trace,
        )
        .await;
        if mark == default.timestamp() + 60 {
            at_default = Some(central_notices(&stack).await);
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

    // Assert: Central applied the cadence and the board writes.
    assert!(
        matches!(
            &cadence.result,
            LinkToolResult::Answered {
                reply: ReplyPayload::Mail(CentralMailResult::Done(
                    CentralMailAnswer::NoticeCadenceSet {
                        cadence: NoticeCadence::M55
                    }
                ))
            }
        ),
        "{cadence:?}"
    );
    assert_eq!(
        cadence.text,
        "Notice cadence set: m55. Central writes your board notices every 55 minutes."
    );
    assert!(joined.result.succeeded(), "{joined:?}");
    assert_eq!(landed.answered.len(), 1, "{landed:?}");
    assert!(default < chosen, "the case needs distinct due times");
    // Nothing was written at the default cadence's due time.
    assert_eq!(
        at_default,
        Some(vec![]),
        "a notice was written at {default}"
    );
    // One board notice for the author, written at the chosen cadence's due time and delivered:
    // Central recorded this Mac's Delivered receipt.
    assert_eq!(
        notices,
        [CentralNotice {
            recipient: author_actor,
            written_at: chosen,
            state: "delivered".to_owned(),
        }],
        "the default cadence would be due {default}\n{trace}"
    );
    // This Mac handed it once to the ready author session, after it was written.
    let [notice] = handed.as_slice() else {
        panic!(
            "the ready session was not handed exactly one notice: {handed:?}; {events:?}\n{trace}"
        );
    };
    assert_eq!(notice.session, AUTHOR);
    assert!(notice.taken_at >= chosen, "handed at {}", notice.taken_at);
    assert_eq!(
        notice.text,
        format!(
            "You have 2 new board changes in workspace {workspace}. Read them with inbox_fetch."
        ),
        "the neighbour's join and post"
    );
    assert!(
        unfinished_on_this_mac.corrupt_rows.is_empty() && unfinished_on_this_mac.healthy.is_empty(),
        "the handed notice is finished on this Mac: {unfinished_on_this_mac:?}\n{trace}"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, CustodyTaskEvent::Failed(_))),
        "{events:?}"
    );
    stack.close().await;
}
