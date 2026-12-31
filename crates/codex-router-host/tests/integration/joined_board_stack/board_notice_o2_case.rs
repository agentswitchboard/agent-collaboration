//! notices/DEL-01 O2 end-to-end bad-notice isolation across the joined stack: real Tokio Central,
//! live machine link, and enrolled Mac custody.
//!
//! Combines three concurrent faults ahead of a healthy recipient (`NEIGHBOUR`):
//! 1. Central O2: `AUTHOR`'s pending `mail_notification_windows` row has a damaged `due_at`,
//!    which fails isolated under `engine_work_attempts` (`notice_window`, `failing`, `corrupt_row`).
//! 2. Mac O2 fairness: a stalled Mac session (`board-aaa-stalled`) sorting before `NEIGHBOUR`
//!    takes only its equal share of the mark.
//! 3. Mac O2 store isolation: a corrupt Mac inbox row stays quarantined in `corrupt_rows` and
//!    surfaces on operator diagnostics.
//!
//! Despite all three faults, `NEIGHBOUR`'s healthy `m55` board notice fires at its exact
//! configured cadence (not the `m15` default), crosses the live link, records `Delivered` on
//! Central, and hands over cleanly to `NEIGHBOUR` inside the exact same first eligible mark.
use router_clock::ClockNow as _;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use central_storage::SqlValue;
use collaboration_client::{
    switchboard_coordination_ports::notice_tools::{NoticeCadence, NoticeCadenceSetArguments},
    switchboard_workspace_ports::link_tool_result::LinkToolResult,
};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use serde_json::json;
use switchboard_machine_core_store::{BoardNoticeHandoff, InboxDecision, InboxOfferExpiry};
use switchboard_message_custody::{
    custody_operator::CustodyOperatorEvent,
    custody_task::CustodyTaskEvent,
    handover::{NoticePreTakeRefusal, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
};
use tokio::process::Command;
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    ChangeEvent, ChangePosition, ItemRef as ModelItemRef, Timestamp,
    central_mail::{MessageBody, MessageRecord, NoticeItem},
};

use super::{
    board_notice_case::{
        ACTORS, CentralNotice, HandedNotice, MAX_ROUNDS, NOTHING_DUE_ROUNDS, ReadyRun,
        ReceiptSchedule, YIELDS_PER_ROUND, begin_notice_minute, central_notices, delivered,
        due_after, text,
    },
    stack_fixture::{AUTHOR, JoinedBoardStack, NEIGHBOUR, move_clock, request, session},
};

const O2_CASE: u8 = 0x4f;
/// `AUTHOR` ("board-author") is a registered local session that sorts alphabetically before
/// `NEIGHBOUR` ("board-neighbour"), so stalling `AUTHOR`'s readiness exercises worst-case O2 order.
const STALLED_MAC_SESSION: &str = AUTHOR;
const STALLED_MAC_NOTICE: &str = "019f0000-0000-7000-8000-000000004f01";
const CORRUPT_MAC_NOTICE: &str = "019f0000-0000-7000-8000-000000004f02";
const NOTICE_WINDOWS: &str = "SELECT window_id, recipient_actor FROM mail_notification_windows";
const FAILED_NOTICE_ATTEMPTS: &str = "SELECT subject_key, state, last_failure FROM engine_work_attempts WHERE machine_kind = 'notice_window'";

struct O2NoticePort {
    clock: Arc<ManualClock>,
    handed: Arc<Mutex<Vec<HandedNotice>>>,
    probed: Arc<Mutex<Vec<(Timestamp, String)>>>,
    /// Held `false` while waiting for Central to write `NEIGHBOUR`'s notice AND record this Mac's
    /// `Delivered` receipt, so `NEIGHBOUR`'s notice stays durably `Waiting` into the fixed
    /// `first_eligible_mark` where `AUTHOR` sorts ahead of `NEIGHBOUR` and stalls.
    neighbour_ready: Arc<AtomicBool>,
    /// Set when the faults are seeded; from then on `AUTHOR`'s session never says whether it can
    /// take input. Before that it takes its own write-outcome entry (messages R13), so that entry
    /// is settled before `first_eligible_mark` and only the board pass runs there.
    author_stalled: Arc<AtomicBool>,
    /// Each write-outcome entry a session took: its session and text.
    outcome_entries: Arc<Mutex<Vec<(String, String)>>>,
}

/// A session that is not taking board notices yet: it takes its own write-outcome entry and
/// proves it never wrote anything else, so a board notice returns to `Waiting`.
struct OutcomeEntriesOnly {
    clock: Arc<ManualClock>,
    outcome_entries: Arc<Mutex<Vec<(String, String)>>>,
}

impl ManagedNoticeRun for OutcomeEntriesOnly {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        if notice.write_outcomes().is_none() {
            return Box::pin(async {
                NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake)
            });
        }
        let taken_at = self.clock.utc_now();
        notice.while_live(|| {
            self.outcome_entries.lock().unwrap().push((
                notice.target().session_id.as_str().to_owned(),
                notice.text(),
            ));
        });
        Box::pin(async move { NoticeWriteOutcome::Written { taken_at } })
    }
}

impl O2NoticePort {
    fn outcome_entries_only(&self) -> Box<dyn ManagedNoticeRun> {
        Box::new(OutcomeEntriesOnly {
            clock: self.clock.clone(),
            outcome_entries: self.outcome_entries.clone(),
        })
    }
}

impl ManagedNoticePort for O2NoticePort {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let now = self.clock.utc_now();
        self.probed
            .lock()
            .unwrap()
            .push((now, target.session_id.as_str().to_owned()));
        if target.session_id.as_str() == STALLED_MAC_SESSION {
            if self.author_stalled.load(Ordering::SeqCst) {
                return Box::pin(std::future::pending());
            }
            let run = self.outcome_entries_only();
            return Box::pin(async move { Ok(run) });
        }
        if target.session_id.as_str() == NEIGHBOUR {
            if !self.neighbour_ready.load(Ordering::SeqCst) {
                let run = self.outcome_entries_only();
                return Box::pin(async move { Ok(run) });
            }
            let run = Box::new(ReadyRun {
                clock: self.clock.clone(),
                handed: self.handed.clone(),
            }) as Box<dyn ManagedNoticeRun>;
            return Box::pin(async move { Ok(run) });
        }
        Box::pin(async { Err(NoticeDeferred::NotOpen) })
    }
}

fn seed_local_board_notice(
    message_id: &str,
    machine_id: workspace_ids::MachineId,
    session_name: &str,
    workspace_id: workspace_ids::WorkspaceId,
    at: Timestamp,
) -> MessageRecord {
    let mut record = MessageRecord::queued_central(
        message_id.parse::<MessageId>().unwrap(),
        SessionRef {
            machine_id,
            session_id: session(session_name),
        },
        MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id,
                thread_id: None,
                change_id: "019f0000-0000-7000-8001-000000004f11".parse().unwrap(),
                position: ChangePosition::try_from(1).unwrap(),
                item: ModelItemRef::Post("019f0000-0000-7000-8002-000000004f11".parse().unwrap()),
                actor: "019f0000-0000-7000-8000-000000004f12".parse().unwrap(),
                event: ChangeEvent::Posted,
            }],
        },
        at,
    );
    record.updated_at = at;
    record
}

async fn corrupt_mac_inbox_row(database: &Path, message_id: &str) {
    let sql = format!(
        "UPDATE inbox_messages SET delivery_state_json = '{{' WHERE message_id = '{message_id}';"
    );
    let output = Command::new("sqlite3")
        .arg("-batch")
        .arg("-cmd")
        .arg(".timeout 5000")
        .arg(database)
        .arg(&sql)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "fixture SQLite failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn notice_mark_report(
    stack: &JoinedBoardStack,
    due: Timestamp,
    mark: Timestamp,
    probed: &Mutex<Vec<(Timestamp, String)>>,
    events: &[CustodyTaskEvent],
) -> String {
    let central = stack.central_fixture();
    let runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let engine = runtime.runtime();
    let notices = central_notices(stack).await;
    let windows = stack
        .read_central("SELECT window_id, recipient_actor, due_at FROM mail_notification_windows")
        .await;
    let attempts = stack.read_central(FAILED_NOTICE_ATTEMPTS).await;
    let scan = stack
        .mac_inbox()
        .await
        .scan_board_notice_handoffs()
        .await
        .unwrap();
    let waiting: Vec<_> = scan
        .healthy
        .iter()
        .filter(|row| row.handoff == BoardNoticeHandoff::Waiting)
        .map(|row| (row.target.session_id.as_str(), row.message_id.as_str()))
        .collect();
    let sessions: Vec<_> = probed
        .lock()
        .unwrap()
        .iter()
        .filter(|(at, _)| *at == mark)
        .map(|(_, session)| session.clone())
        .collect();
    let batch_starts: Vec<_> = engine
        .due_batch_starts()
        .into_iter()
        .filter(|start| *start >= due.timestamp_millis())
        .collect();
    let units: Vec<_> = engine
        .due_unit_starts()
        .into_iter()
        .filter(|unit| unit.batch_start_unix_millis == mark.timestamp_millis())
        .map(|unit| (unit.machine_kind, unit.subject_key))
        .collect();
    format!(
        "{mark} Central notices={notices:?} windows(id,recipient,due)={windows:?} \
         attempts(id,state,failure)={attempts:?} batch_starts_since_due_ms={batch_starts:?} \
         units={units:?} \
         window_invocations={} alarm={:?} failures={:?} Mac probed={sessions:?} \
         waiting(session,message)={waiting:?} events={events:?}",
        engine.legacy_unit_invocations().windows,
        engine.statement_host().published_alarm(),
        engine.alarm_failures(),
    )
}

#[tokio::test]
async fn a_bad_central_window_and_stalled_mac_session_never_block_healthy_board_notice_delivery() {
    let mut handed_store = None;
    let mut probed_store = None;
    let neighbour_ready = Arc::new(AtomicBool::new(false));
    let port_ready = neighbour_ready.clone();
    let author_stalled = Arc::new(AtomicBool::new(false));
    let port_stalled = author_stalled.clone();
    let outcome_entries = Arc::new(Mutex::new(Vec::new()));
    let port_outcome_entries = outcome_entries.clone();
    let mut stack = JoinedBoardStack::start_with_notice_port(O2_CASE, |clock| {
        let handed = Arc::new(Mutex::new(Vec::new()));
        let probed = Arc::new(Mutex::new(Vec::new()));
        handed_store = Some(handed.clone());
        probed_store = Some(probed.clone());
        Some(Arc::new(O2NoticePort {
            clock,
            handed,
            probed,
            neighbour_ready: port_ready,
            author_stalled: port_stalled,
            outcome_entries: port_outcome_entries,
        }) as Arc<dyn ManagedNoticePort>)
    })
    .await;
    let handed = handed_store.unwrap();
    let probed = probed_store.unwrap();
    let workspace = stack.workspace.to_string();
    let thread = stack.thread.to_string();

    // Both AUTHOR and NEIGHBOUR set m55 cadence; NEIGHBOUR joins the thread.
    for (caller, idx) in [(AUTHOR, 5u8), (NEIGHBOUR, 6u8)] {
        let set = stack
            .client
            .notice_cadence_set(NoticeCadenceSetArguments {
                caller_session_id: session(caller),
                cadence: NoticeCadence::M55,
                request_id: Some(request(O2_CASE, idx)),
            })
            .await
            .unwrap();
        assert!(set.result.succeeded(), "{set:?}");
    }
    let joined = stack
        .client
        .thread_join(
            serde_json::from_value(json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
                "threadId":thread,"role":"participant","requestId":request(O2_CASE, 7)}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(joined.result.succeeded(), "{joined:?}");

    // Restart Central from SQLite so both cadences come from durable storage, then create
    // pending notice windows for both AUTHOR and NEIGHBOUR.
    stack.restart_central().await;
    for (caller, body, idx) in [
        (NEIGHBOUR, "Neighbour update for author", 8u8),
        (AUTHOR, "Author update for neighbour", 9u8),
    ] {
        let posted = stack
            .client
            .thread_post(
                serde_json::from_value(json!({"callerSessionId":caller,"workspaceId":workspace,
                    "threadId":thread,"body":body,"addressees":[],
                    "requestId":request(O2_CASE, idx)}))
                .unwrap(),
            )
            .await
            .unwrap();
        if let LinkToolResult::InOutbox { flush_at, .. } = posted.result {
            let flushed = stack
                .flush_until_answered(SyncTime::from_unix_millis(flush_at.timestamp_millis()))
                .await;
            assert_eq!(flushed.answered.len(), 1, "{flushed:?}");
        } else {
            assert!(posted.result.succeeded(), "{posted:?}");
        }
    }

    let actors = stack.read_central(ACTORS).await;
    let actor_for = |name: &str| {
        actors
            .iter()
            .find(|row| text(&row[1]).contains(&format!("\"sessionId\":\"{name}\"")))
            .map(|row| text(&row[0]).to_owned())
            .unwrap()
    };
    let author_actor = actor_for(AUTHOR);
    let neighbour_actor = actor_for(NEIGHBOUR);

    // Fault 1 (Central O2): damage AUTHOR's pending notice window row in Central SQLite.
    let windows = stack.read_central(NOTICE_WINDOWS).await;
    let author_window_id = windows
        .iter()
        .find(|row| text(&row[1]) == author_actor)
        .map(|row| text(&row[0]).to_owned())
        .expect("AUTHOR must have a pending notice window before damage");
    stack
        .mutate_central_row(
            "UPDATE mail_notification_windows SET due_at = 'not-a-timestamp' WHERE window_id = ?",
            vec![SqlValue::Text(author_window_id.clone())],
        )
        .await;

    let landed_at = stack.clock.utc_now();
    let machine_id = stack.author.address().machine_id.clone();

    // Act 1: step minute-by-minute past m15 (default) through m55 (chosen) until BOTH:
    // (a) Central records this Mac's `Delivered` receipt for NEIGHBOUR's m55 notice, AND
    // (b) this Mac durably holds NEIGHBOUR's notice in `Waiting` state while `neighbour_ready`
    //     is false (so NEIGHBOUR has been probed and deferred on the preceding mark, guaranteeing
    //     `board_pass_start = Some(NEIGHBOUR)` before we seed `AUTHOR`).
    let chosen = due_after(landed_at, NoticeCadence::M55);
    let default = due_after(landed_at, NoticeCadence::M15);
    assert!(default < chosen, "the case needs distinct due times");

    let mut mark = (landed_at.timestamp() / 60 + 1) * 60;
    let mut at_default = None;
    let mut settled_delivery_mark = None;
    let mut events = Vec::new();
    let mut mark_reports = Vec::new();
    while mark <= chosen.timestamp() + 5 * 60 {
        let (rounds, schedule) = if mark < chosen.timestamp() {
            (NOTHING_DUE_ROUNDS, ReceiptSchedule::WholeMinutesOnly)
        } else {
            (MAX_ROUNDS, ReceiptSchedule::IncludeWake)
        };
        let (first_round, mut later_wake) = begin_notice_minute(&stack, mark, schedule).await;
        let mark_ts = Timestamp::from_timestamp(mark, 0).unwrap();
        for round in first_round..=rounds {
            for _ in 0..YIELDS_PER_ROUND {
                tokio::task::yield_now().await;
            }
            if mark_ts < chosen {
                continue;
            }
            let probed_at_mark = probed
                .lock()
                .unwrap()
                .iter()
                .any(|(at, session_id)| *at == mark_ts && session_id == NEIGHBOUR);
            // Give handover its exact-minute probe before visiting a later receipt wake.
            // At the due mark the notice may arrive after that pass has already finished.
            if let Some(wake) = later_wake
                && (probed_at_mark || round >= rounds / 2)
                && (mark_ts > chosen || !central_notices(&stack).await.is_empty())
            {
                stack.wait_link_at_rest().await;
                let waiting_for_offer = stack.mac.system.central_calls().registered_link().is_ok()
                    && round < rounds / 2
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
            if delivered(&stack).await && probed_at_mark {
                let scan = stack
                    .mac_inbox()
                    .await
                    .scan_board_notice_handoffs()
                    .await
                    .unwrap();
                if scan.healthy.iter().any(|row| {
                    row.target.session_id.as_str() == NEIGHBOUR
                        && row.handoff == BoardNoticeHandoff::Waiting
                }) {
                    settled_delivery_mark = Some(mark);
                    break;
                }
            }
        }
        let first_event = events.len();
        while let Ok(event) = stack.mac.events.try_recv() {
            events.push(event);
        }
        if mark >= chosen.timestamp() {
            mark_reports.push(
                notice_mark_report(&stack, chosen, mark_ts, &probed, &events[first_event..]).await,
            );
        }
        if mark == default.timestamp() + 60 {
            at_default = Some(central_notices(&stack).await);
        }
        if settled_delivery_mark.is_some() {
            break;
        }
        mark += 60;
    }

    let delivery_mark_secs = settled_delivery_mark.unwrap_or_else(|| {
        panic!(
            "Central must record Delivered and Mac must defer NEIGHBOUR (due {chosen})\n{}",
            mark_reports.join("\n")
        )
    });
    // Let any remaining in-flight yields on `delivery_mark_secs` finish before seeding faults.
    for _ in 0..NOTHING_DUE_ROUNDS {
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
    }
    assert!(
        handed.lock().unwrap().is_empty(),
        "NEIGHBOUR was held busy so it enters first_eligible_mark durably Waiting"
    );

    // Seed Fault 2 (stalled AUTHOR sorting ahead of NEIGHBOUR via exact wrap-around after
    // `board_pass_start = Some(NEIGHBOUR)`) and Fault 3 (corrupt inbox row), release
    // `neighbour_ready`, and fix `first_eligible_mark = delivery_mark_secs + 60` ONCE.
    {
        let mut mac_inbox = stack.mac_inbox().await;
        for (msg_id, target_session) in [
            (STALLED_MAC_NOTICE, STALLED_MAC_SESSION),
            (CORRUPT_MAC_NOTICE, "board-corrupt"),
        ] {
            let record = seed_local_board_notice(
                msg_id,
                machine_id.clone(),
                target_session,
                stack.workspace.clone(),
                chosen,
            );
            mac_inbox
                .record_delivery(
                    &record,
                    InboxDecision::Accepted,
                    chosen.timestamp_millis(),
                    InboxOfferExpiry::SystemWithoutExpiry,
                )
                .await
                .unwrap();
            mac_inbox
                .mark_receipt_confirmed(&record.message_id, chosen.timestamp_millis())
                .await
                .unwrap();
        }
        corrupt_mac_inbox_row(&stack.mac_database_path(), CORRUPT_MAC_NOTICE).await;
    }
    // Both posters were told of their own accepted post once (messages R13) before the faults,
    // so no write-outcome entry is owed inside `first_eligible_mark`.
    let mut told = outcome_entries.lock().unwrap().clone();
    told.sort();
    author_stalled.store(true, Ordering::SeqCst);
    probed.lock().unwrap().clear();
    neighbour_ready.store(true, Ordering::SeqCst);

    // Act 2: fixed single-mark deadline — NEVER overwritten, and ZERO extra marks stepped after
    // handoff before reading `probed_in_mark`.
    let first_eligible_mark_secs = delivery_mark_secs + 60;
    let first_eligible_mark = Timestamp::from_timestamp(first_eligible_mark_secs, 0).unwrap();
    stack.renew_mac_credential().await;
    stack.wait_link_at_rest().await;
    move_clock(
        &stack.clock,
        stack
            .clock
            .wall_deadline(SyncTime::from_unix_millis(first_eligible_mark_secs * 1_000)),
    );
    for _ in 0..MAX_ROUNDS {
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
        if !probed.lock().unwrap().is_empty() {
            break;
        }
    }
    // Advance exactly half a mark (+30s) inside `first_eligible_mark` so STALLED_MAC_SESSION's
    // equal share expires and NEIGHBOUR is served inside `[first_eligible_mark, +60s)`.
    stack.wait_link_at_rest().await;
    move_clock(
        &stack.clock,
        stack.clock.wall_deadline(SyncTime::from_unix_millis(
            (first_eligible_mark_secs + 30) * 1_000,
        )),
    );
    for _ in 0..MAX_ROUNDS {
        for _ in 0..YIELDS_PER_ROUND {
            tokio::task::yield_now().await;
        }
        if !handed.lock().unwrap().is_empty() {
            let scan = stack
                .mac_inbox()
                .await
                .scan_board_notice_handoffs()
                .await
                .unwrap();
            if !scan
                .healthy
                .iter()
                .any(|row| row.target.session_id.as_str() == NEIGHBOUR)
            {
                break;
            }
        }
    }
    while let Ok(event) = stack.mac.events.try_recv() {
        events.push(event);
    }

    let notices = central_notices(&stack).await;
    let failed_attempts = stack.read_central(FAILED_NOTICE_ATTEMPTS).await;
    let handed_notices = handed.lock().unwrap().clone();
    let probed_in_mark: Vec<String> = probed
        .lock()
        .unwrap()
        .iter()
        .filter(|(at, _)| {
            *at >= first_eligible_mark && *at < first_eligible_mark + chrono::TimeDelta::seconds(60)
        })
        .map(|(_, session_id)| session_id.clone())
        .collect();
    let mac_scan = stack
        .mac_inbox()
        .await
        .scan_board_notice_handoffs()
        .await
        .unwrap();

    // Assert 1: Nothing was written at the default m15 cadence.
    assert_eq!(at_default, Some(vec![]), "no notice due at m15 {default}");
    assert_eq!(
        told,
        [AUTHOR, NEIGHBOUR]
            .map(|poster| (poster.to_owned(), "Outbox outcomes: 1 accepted.".to_owned())),
        "each poster is told once that Central accepted its post"
    );
    assert_eq!(
        outcome_entries.lock().unwrap().len(),
        2,
        "no write-outcome entry is offered again"
    );

    // Assert 2: AUTHOR's damaged Central window failed isolated under engine_work_attempts.
    let author_attempt = failed_attempts.iter().find(|row| {
        text(&row[0]) == author_window_id
            && text(&row[1]) == "failing"
            && text(&row[2]) == "corrupt_row"
    });
    assert!(
        author_attempt.is_some(),
        "AUTHOR's damaged window must fail isolated under notice_window: {failed_attempts:?}"
    );

    // Assert 3: NEIGHBOUR's healthy Central notice fired at exact m55 due time and recorded Delivered.
    assert_eq!(
        notices,
        [CentralNotice {
            recipient: neighbour_actor,
            written_at: chosen,
            state: "delivered".to_owned(),
        }],
        "only NEIGHBOUR's healthy m55 notice should be written and delivered"
    );

    // Assert 4: Inside `first_eligible_mark`, Mac probed STALLED_MAC_SESSION first and still
    // handed NEIGHBOUR's notice strictly within `[first_eligible_mark, first_eligible_mark + 60s)`.
    assert_eq!(
        probed_in_mark,
        vec![STALLED_MAC_SESSION.to_owned(), NEIGHBOUR.to_owned()],
        "STALLED_MAC_SESSION must be probed first and NEIGHBOUR second inside first_eligible_mark"
    );
    let [handed_notice] = handed_notices.as_slice() else {
        panic!("NEIGHBOUR was not handed exactly one notice: {handed_notices:?}; {events:?}");
    };
    assert_eq!(handed_notice.session, NEIGHBOUR);
    assert!(
        handed_notice.taken_at >= first_eligible_mark
            && handed_notice.taken_at < first_eligible_mark + chrono::TimeDelta::seconds(60),
        "NEIGHBOUR must be served strictly inside fixed first_eligible_mark={first_eligible_mark}, taken={}",
        handed_notice.taken_at
    );
    assert_eq!(
        handed_notice.text,
        format!(
            "You have 1 new board change in workspace {workspace}. Read them with inbox_fetch."
        )
    );
    assert_eq!(
        mac_scan
            .corrupt_rows
            .iter()
            .map(|row| row.key.as_str())
            .collect::<Vec<_>>(),
        vec![CORRUPT_MAC_NOTICE],
        "corrupt Mac inbox row must remain isolated"
    );
    assert_eq!(
        mac_scan
            .healthy
            .iter()
            .map(|row| (row.message_id.as_str(), row.handoff))
            .collect::<Vec<_>>(),
        vec![(STALLED_MAC_NOTICE, BoardNoticeHandoff::Waiting)],
        "only the stalled Mac session's notice should remain Waiting; NEIGHBOUR's is Handed"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            CustodyTaskEvent::Operator(CustodyOperatorEvent::CorruptInboxRow(row))
                if row.key == CORRUPT_MAC_NOTICE
        )),
        "corrupt Mac row must surface on operator diagnostics: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, CustodyTaskEvent::Failed(_))),
        "{events:?}"
    );
    stack.close().await;
}
