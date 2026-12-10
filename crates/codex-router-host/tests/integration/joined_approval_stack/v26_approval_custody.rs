//! V26, DEL-13's custody, restart and merger half, on the real joined path: the shipped
//! `compose_approval_core`, `ApprovalCustodyService`, the Router's session-log writer, the real
//! `ApprovalLinkBridge` to a real local Central, and the internal approval-view merger.
//!
//! - A wait reaches the link only after its private record is forced; a force that cannot be
//!   saved offers Central nothing and refuses the ask locally (R49).
//! - The log file holds only the private reference, turn, Router run and local state: no
//!   offer, answer or label text anywhere in the database or its write-ahead file.
//! - A restart closes an open wait in the log as interrupted and does not raise it again.
//! - The merger trusts Central in both directions of disagreement, answers "unavailable" when
//!   Central cannot be asked, and the build that reads the log as the pending list fails.
//!
//! External `R56` serving is DEL-14's and the real Central list read is approvals/DEL-16's;
//! neither is claimed here.

#![expect(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "integration test fixtures fail directly on unexpected wire, Central or log state"
)]

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, OfferedOptionId,
};
use central_person_link_client::{PersonLinkClient, approvals::ApprovalDecisionOutcome};
use codex_router_host::compose_approval_core;
use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_central_link::DialAddress;
use switchboard_message_system::{CloseReport, test_support::KnownRecipient};
use switchboard_session_log::{
    ApprovalView, ApprovalViewEntry, CentralApprovalList, CentralApprovalState,
    SessionLogEventPayload, SessionLogStore, StoredApprovalWait, WaitCloseState, WaitLocalState,
    merge_approval_view,
};
use switchboard_session_registration::ApprovalSessionRecord;
use workspace_ids::RequestId;

use super::fixture::{AGENT_SESSION, JoinedApprovalStack};

/// Text only the offer and the answer carry; none of it may reach the session log.
const OFFER_TEXT: [&str; 3] = [
    "v26-offer-option-allow",
    "V26 offered allow label",
    "V26 offered tool title",
];

/// The agent's own id for the tool call the wait is about: the wait's item in the log (R49).
const TOOL_CALL: &str = "v26-tool-call";

fn session_log_path(stack: &JoinedApprovalStack) -> PathBuf {
    stack.central.root_path().join("mac-session-log.sqlite")
}

async fn announce_tool_call(stack: &mut JoinedApprovalStack) {
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": AGENT_SESSION,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": TOOL_CALL,
                    "title": OFFER_TEXT[2],
                    "kind": "execute",
                    "status": "pending"
                }
            }
        }))
        .await;
    stack.agent.sync().await;
}

async fn ask_permission(stack: &mut JoinedApprovalStack, id: u64) {
    stack
        .agent
        .send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": AGENT_SESSION,
                "toolCall": {"toolCallId": TOOL_CALL, "title": OFFER_TEXT[2], "kind": "execute"},
                "options": [
                    {"optionId": OFFER_TEXT[0], "name": OFFER_TEXT[1], "kind": "allow_once"}
                ]
            }
        }))
        .await;
}

async fn waiting_at_central(person: &mut PersonLinkClient) -> Vec<String> {
    let ApprovalListReply::Page { items, .. } = person
        .list_approvals(ApprovalListFilter::Waiting)
        .await
        .unwrap();
    items
        .into_iter()
        .map(|item| item.request_id.to_string())
        .collect()
}

fn central_list(waiting: &[String], decided: &[String]) -> CentralApprovalList {
    let mut listed = BTreeMap::new();
    for private_ref in waiting {
        listed.insert(private_ref.clone(), CentralApprovalState::Waiting);
    }
    for private_ref in decided {
        listed.insert(private_ref.clone(), CentralApprovalState::Decided);
    }
    CentralApprovalList::Listed(listed)
}

/// The wrong build: the log's open waits read as the pending list, without Central.
fn pending_from_log_alone(waits: &[StoredApprovalWait]) -> Vec<String> {
    waits
        .iter()
        .filter(|wait| wait.local_state == WaitLocalState::Open)
        .map(|wait| wait.private_ref.clone())
        .collect()
}

fn pending_in(view: &ApprovalView) -> Vec<String> {
    match view {
        ApprovalView::Unavailable => Vec::new(),
        ApprovalView::Listed(entries) => entries
            .iter()
            .filter_map(|entry| match entry {
                ApprovalViewEntry::Waiting { private_ref } => Some(private_ref.clone()),
                ApprovalViewEntry::NoLongerWaiting { .. } => None,
            })
            .collect(),
    }
}

/// Reads the log's waits through a separate connection until `done` holds for them.
async fn log_waits_until(
    log: &std::path::Path,
    done: impl Fn(&[StoredApprovalWait]) -> bool,
) -> Vec<StoredApprovalWait> {
    let mut store = SessionLogStore::open(log).await.unwrap();
    let mut waits = Vec::new();
    for _ in 0..20_000 {
        waits = store.approval_waits().await.unwrap();
        if done(&waits) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        done(&waits),
        "the session log never reached the expected waits: {waits:?}"
    );
    waits
}

fn assert_offer_text_never_saved(log: &std::path::Path) {
    let mut files = vec![log.to_path_buf()];
    let wal = PathBuf::from(format!("{}-wal", log.display()));
    if wal.exists() {
        files.push(wal);
    }
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        for text in OFFER_TEXT {
            assert!(
                !bytes
                    .windows(text.len())
                    .any(|window| window == text.as_bytes()),
                "{text:?} was found in {}",
                file.display()
            );
        }
    }
}

/// One numbered approval-wait event: its kind, private reference, turn, item and, for a
/// close, the local state it records.
type WaitEventRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<WaitCloseState>,
);

/// The session's numbered approval-wait events, read back through a separate connection.
async fn numbered_wait_events(
    stack: &JoinedApprovalStack,
    log: &std::path::Path,
) -> Vec<WaitEventRow> {
    let board = collaboration_protocol::ProviderIdentity::session_to_board(
        &stack.session_ref(AGENT_SESSION),
    )
    .unwrap();
    let mut store = SessionLogStore::open(log).await.unwrap();
    let head = store
        .head(&switchboard_session_events::session_log_key(&board))
        .await
        .unwrap()
        .unwrap();
    store
        .events_after(&head.history_id, 0, 1_000)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::ApprovalWaitOpened {
                private_ref,
                turn_id,
                item_id,
            } => Some((
                "approvalWaitOpened".to_owned(),
                private_ref,
                turn_id.map(|id| id.as_str().to_owned()),
                item_id.map(|id| id.as_str().to_owned()),
                None,
            )),
            SessionLogEventPayload::ApprovalWaitClosed {
                private_ref,
                turn_id,
                item_id,
                local_state,
            } => Some((
                "approvalWaitClosed".to_owned(),
                private_ref,
                turn_id.map(|id| id.as_str().to_owned()),
                item_id.map(|id| id.as_str().to_owned()),
                Some(local_state),
            )),
            SessionLogEventPayload::TurnStarted { .. }
            | SessionLogEventPayload::TurnEnded { .. }
            | SessionLogEventPayload::TurnInterrupted { .. }
            | SessionLogEventPayload::ItemOpened { .. }
            | SessionLogEventPayload::ItemFinished { .. }
            | SessionLogEventPayload::ItemCorrected { .. }
            | SessionLogEventPayload::ItemInterrupted { .. }
            | SessionLogEventPayload::Refilled { .. }
            | SessionLogEventPayload::Command { .. }
            | SessionLogEventPayload::TitleChanged { .. }
            | SessionLogEventPayload::Forked { .. } => None,
        })
        .collect()
}

/// The wait's saved local state, read through a separate read-only connection.
async fn saved_wait_state(log: &std::path::Path, private_ref: &str) -> Option<WaitLocalState> {
    let mut reader =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(log).read_only(true))
            .await
            .unwrap();
    let stored: Option<String> =
        sqlx::query_scalar("SELECT local_state FROM approval_waits WHERE private_ref = ?")
            .bind(private_ref)
            .fetch_optional(&mut reader)
            .await
            .unwrap();
    stored.map(|state| state.parse().unwrap())
}

/// Each Raise's private reference and its wait's saved state at the moment the real bridge
/// handed the Raise to the live link, before Central could receive it.
type RaisesAtBridge = Arc<std::sync::Mutex<Vec<(String, Option<WaitLocalState>)>>>;

fn observe_raises_at_bridge(stack: &JoinedApprovalStack, log: &std::path::Path) -> RaisesAtBridge {
    let at_bridge: RaisesAtBridge = Arc::default();
    let observed = Arc::clone(&at_bridge);
    let log = log.to_path_buf();
    stack.core.link_bridge.observe_raises_at_bridge(Arc::new(
        move |raise: &approval_request_protocol::Raise| {
            let private_ref = raise.request_id().to_string();
            let saved = tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(saved_wait_state(&log, &private_ref))
            });
            observed.lock().unwrap().push((private_ref, saved));
        },
    ));
    at_bridge
}

/// How many quarter-second clock steps the Mac gets to redial once Central serves again.
const REDIAL_STEPS: usize = 480;
/// How many yields one bounded wait for the link spends before giving up.
const LINK_YIELDS: usize = 20_000;

/// Central's machine link goes down as an outage would; returns once the bridge has seen the
/// live connection go (a lost connection, not an ended enrollment).
async fn drop_link(stack: &mut JoinedApprovalStack) {
    stack.central.interrupt_link().await.unwrap();
    for _ in 0..LINK_YIELDS {
        if stack.core.link_bridge.current_router_run().is_none() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        stack.core.link_bridge.current_router_run().is_none(),
        "the bridge never saw the interrupted connection go"
    );
}

/// Central serves the link again; the manual clock is stepped until the Mac has redialled and
/// the bridge holds a live connection for the same Router run. Bounded by steps, never by time.
async fn restore_link(stack: &mut JoinedApprovalStack, run_before: &workspace_ids::RouterRunId) {
    stack.central.resume_link().await.unwrap();
    let mut restored = None;
    'steps: for _ in 0..REDIAL_STEPS {
        for _ in 0..LINK_YIELDS / 10 {
            restored = stack.core.link_bridge.current_router_run();
            if restored.is_some() {
                break 'steps;
            }
            tokio::task::yield_now().await;
        }
        stack
            .clock
            .advance(std::time::Duration::from_millis(250))
            .unwrap();
    }
    assert_eq!(
        restored.as_ref(),
        Some(run_before),
        "the Mac redials within {REDIAL_STEPS} clock steps and keeps the Router run"
    );
}

async fn reply_to(stack: &mut JoinedApprovalStack, id: u64) -> Value {
    let reply = stack.agent.read().await;
    assert_eq!(reply["id"], id, "{reply}");
    reply
}

/// Multi-threaded so the bridge observer can read the log while the Raise is held at the bridge.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v26_approval_custody_a_wait_reaches_central_only_once_its_private_record_is_forced() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    announce_tool_call(&mut stack).await;
    let log = session_log_path(&stack);
    let at_bridge = observe_raises_at_bridge(&stack, &log);
    let mut person = stack.signin.client();

    // 1. Another connection holds the log's write lock: the force cannot be saved.
    let mut holder = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&log)
            .busy_timeout(std::time::Duration::ZERO),
    )
    .await
    .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .unwrap();
    ask_permission(&mut stack, 4001).await;
    let while_pending = waiting_at_central(&mut person).await;
    // Either the agent is refused or Central was offered the wait; the second fails the record.
    let refused: Result<Value, Vec<String>> = tokio::select! {
        reply = stack.agent.read() => Ok(reply),
        offered = async {
            loop {
                let waiting = waiting_at_central(&mut person).await;
                if !waiting.is_empty() {
                    break waiting;
                }
                tokio::task::yield_now().await;
            }
        } => Err(offered),
    };
    assert!(
        refused.is_ok(),
        "a wait whose record could not be saved reached Central: {refused:?}"
    );
    let refused = refused.unwrap();
    assert_eq!(refused["id"], 4001, "{refused}");
    let after_refusal = waiting_at_central(&mut person).await;
    let crossed_while_unsaved = at_bridge.lock().unwrap().clone();
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();

    assert!(
        while_pending.is_empty(),
        "a wait being forced is not offered"
    );
    assert_eq!(refused["result"]["outcome"]["outcome"], "cancelled");
    assert!(
        after_refusal.is_empty(),
        "a wait whose record could not be saved never reaches Central"
    );
    assert!(
        crossed_while_unsaved.is_empty(),
        "no Raise crossed the bridge for a wait whose record could not be saved: {crossed_while_unsaved:?}"
    );

    // 2. With the log writable, the same ask is forced, then offered, then answered. The log is
    //    read once, at the moment Central first lists the wait: its record is already there.
    ask_permission(&mut stack, 4002).await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let open_waits = SessionLogStore::open(&log)
        .await
        .unwrap()
        .approval_waits()
        .await
        .unwrap();
    let request_id = waiting[0].request_id.clone();
    let private_ref = request_id.to_string();
    assert_eq!(
        at_bridge.lock().unwrap().clone(),
        [(private_ref.clone(), Some(WaitLocalState::Open))],
        "the wait's record was already saved open when its one Raise crossed the bridge"
    );
    assert_eq!(
        open_waits.len(),
        1,
        "the wait's record was forced before Central was offered it, and only that wait has one"
    );
    let saved = &open_waits[0];
    assert_eq!(saved.private_ref, private_ref);
    assert_eq!(saved.local_state, WaitLocalState::Open);
    let turn = stack.turn.0.hyphenated().to_string();
    assert_eq!(saved.turn_id.as_deref(), Some(turn.as_str()));
    assert_eq!(saved.item_id.as_deref(), Some(TOOL_CALL));
    assert_eq!(
        saved.router_run_id,
        stack
            .core
            .link_bridge
            .current_router_run()
            .unwrap()
            .to_string()
    );

    let decided: RequestId = "019f0000-0000-7000-8000-00000000e601".parse().unwrap();
    let outcome = person
        .decide_approval(
            request_id.clone(),
            decided,
            Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    let answered = reply_to(&mut stack, 4002).await;
    assert_eq!(
        answered["result"]["outcome"]["optionId"], OFFER_TEXT[0],
        "the agent gets the offered option back"
    );
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &request_id).await;
    let closed_waits = log_waits_until(&log, |waits| {
        waits
            .iter()
            .all(|wait| wait.local_state == WaitLocalState::Closed)
    })
    .await;
    let waiting_after_decision = waiting_at_central(&mut person).await;
    assert!(
        !waiting_after_decision.contains(&private_ref),
        "Central ended the decided approval"
    );
    let central_after_decision =
        central_list(&waiting_after_decision, std::slice::from_ref(&private_ref));

    // 3. Both numbered wait events name the private reference, the turn and the item, and the
    //    file holds nothing of the offer or the answer.
    assert_eq!(closed_waits.len(), 1);
    assert_eq!(
        numbered_wait_events(&stack, &log).await,
        [
            (
                "approvalWaitOpened".to_owned(),
                private_ref.clone(),
                Some(turn.clone()),
                Some(TOOL_CALL.to_owned()),
                None,
            ),
            (
                "approvalWaitClosed".to_owned(),
                private_ref.clone(),
                Some(turn.clone()),
                Some(TOOL_CALL.to_owned()),
                Some(WaitCloseState::Closed),
            ),
        ]
    );
    assert_offer_text_never_saved(&log);

    // 4. Central decided while this Mac still held the wait: never pending. The build that
    //    reads the log as the pending list shows it pending and fails the record.
    let merged = merge_approval_view(&central_after_decision, &open_waits);
    assert!(pending_in(&merged).is_empty(), "{merged:?}");
    assert_eq!(
        pending_from_log_alone(&open_waits),
        [private_ref],
        "the log-as-pending-list build disagrees with Central and is rejected"
    );
    assert_eq!(
        merge_approval_view(&CentralApprovalList::Unavailable, &closed_waits),
        ApprovalView::Unavailable,
        "Central unavailable is answered unavailable, never an empty list"
    );

    drop(person);
    stack.close().await;
}

/// F2 on the joined path: the agent withdraws its ask while the wait's open is still queued in
/// the real writer. When the open lands late, custody saves one close naming the same turn and
/// item, read back through a separate connection, and nothing about the wait crosses the bridge
/// or reaches Central.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v26_approval_custody_an_ask_withdrawn_while_its_open_is_held_is_closed_once_the_open_lands()
 {
    let mut stack = JoinedApprovalStack::start_with_held_log().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    announce_tool_call(&mut stack).await;
    let log = session_log_path(&stack);
    let at_bridge = observe_raises_at_bridge(&stack, &log);
    let mut person = stack.signin.client();

    ask_permission(&mut stack, 4101).await;
    stack.agent.sync().await;
    stack
        .agent
        .send(
            json!({"jsonrpc": "2.0", "method": "$/cancel_request", "params": {"requestId": 4101}}),
        )
        .await;
    stack.agent.sync().await;
    let saved_while_held = SessionLogStore::open(&log)
        .await
        .unwrap()
        .approval_waits()
        .await
        .unwrap();

    stack.release_session_log();
    let closed = log_waits_until(&log, |waits| {
        !waits.is_empty()
            && waits
                .iter()
                .all(|wait| wait.local_state == WaitLocalState::Closed)
    })
    .await;
    let events = numbered_wait_events(&stack, &log).await;
    let waiting = waiting_at_central(&mut person).await;
    let crossed = at_bridge.lock().unwrap().clone();

    assert!(
        saved_while_held.is_empty(),
        "nothing is saved while the writer is held"
    );
    assert_eq!(
        closed.len(),
        1,
        "one wait, opened late and closed: {closed:?}"
    );
    let private_ref = closed[0].private_ref.clone();
    let turn = stack.turn.0.hyphenated().to_string();
    assert_eq!(
        events,
        [
            (
                "approvalWaitOpened".to_owned(),
                private_ref.clone(),
                Some(turn.clone()),
                Some(TOOL_CALL.to_owned()),
                None,
            ),
            (
                "approvalWaitClosed".to_owned(),
                private_ref,
                Some(turn),
                Some(TOOL_CALL.to_owned()),
                Some(WaitCloseState::Closed),
            ),
        ],
        "the late open is followed by one close naming the same request, turn and item"
    );
    assert!(
        crossed.is_empty(),
        "no Raise crossed the bridge: {crossed:?}"
    );
    assert!(waiting.is_empty(), "nothing reached Central: {waiting:?}");

    drop(person);
    stack.close().await;
}

/// Reconnect over the real link, inside one running Router: Central's machine link has an
/// outage and comes back, and the Mac redials (`ConnectionLost`, then a new live connection
/// for the same run; never an ended enrollment). A wait raised before the outage is answered
/// over the new connection; an ask made during the outage is forced, offered only once the link
/// is back with its record already saved, and answered. Each Raise that crosses the bridge has
/// its record saved open at that moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v26_approval_custody_waits_survive_a_link_outage_and_are_answered_over_the_new_connection()
{
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let run = JoinedApprovalStack::wait_ready_router_run(&stack.core.link_bridge).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    announce_tool_call(&mut stack).await;
    let log = session_log_path(&stack);
    let at_bridge = observe_raises_at_bridge(&stack, &log);
    let mut person = stack.signin.client();

    // 1. Raised before the outage.
    ask_permission(&mut stack, 4201).await;
    let first = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await[0]
        .request_id
        .clone();
    drop(person);

    // 2. The outage; an ask made while it lasts is forced but offered to no one.
    drop_link(&mut stack).await;
    ask_permission(&mut stack, 4202).await;
    stack.agent.sync().await;
    let opened_during_outage = log_waits_until(&log, |waits| waits.len() == 2).await;
    let crossed_during_outage = at_bridge.lock().unwrap().clone();

    // 3. The link comes back for the same run.
    restore_link(&mut stack, &run).await;
    let mut person = stack.signin.client();
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 2).await;
    let second = waiting
        .iter()
        .map(|summary| summary.request_id.clone())
        .find(|request| request != &first)
        .expect("the ask made during the outage reached Central after the reconnect");

    // 4. Both are decided and both answers reach the agent over the new connection.
    for (request, decision) in [
        (&first, "019f0000-0000-7000-8000-00000000e701"),
        (&second, "019f0000-0000-7000-8000-00000000e702"),
    ] {
        let outcome = person
            .decide_approval(
                request.clone(),
                decision.parse().unwrap(),
                Answer::Approval {
                    option_id: OfferedOptionId::new(1).unwrap(),
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
        ));
        JoinedApprovalStack::wait_approval_received_by_holder(&mut person, request).await;
    }
    let mut answered = Vec::new();
    for _ in 0..2 {
        let reply = stack.agent.read().await;
        answered.push((
            reply["id"].as_u64().unwrap(),
            reply["result"]["outcome"]["optionId"].clone(),
        ));
    }
    answered.sort_by_key(|(id, _)| *id);
    let crossed = at_bridge.lock().unwrap().clone();

    assert_eq!(
        opened_during_outage.len(),
        2,
        "the outage did not stop the force"
    );
    assert_eq!(
        crossed_during_outage,
        [(first.to_string(), Some(WaitLocalState::Open))],
        "only the wait raised before the outage crossed the bridge; nothing crossed while it lasted"
    );
    assert!(
        crossed
            .iter()
            .any(|(request, _)| request == &second.to_string()),
        "the ask made during the outage crossed the bridge after the reconnect: {crossed:?}"
    );
    assert!(
        crossed
            .iter()
            .all(|(request, saved)| (request == &first.to_string()
                || request == &second.to_string())
                && saved == &Some(WaitLocalState::Open)),
        "every Raise that crossed the bridge, before or after the outage, had its record saved open: {crossed:?}"
    );
    assert_eq!(
        answered,
        [(4201, json!(OFFER_TEXT[0])), (4202, json!(OFFER_TEXT[0]))],
        "both answers reached the agent over the new connection"
    );

    drop(person);
    stack.close().await;
}

#[tokio::test]
async fn v26_approval_custody_a_restart_closes_the_open_wait_and_raises_nothing_again() {
    let mut stack = JoinedApprovalStack::start().await;
    let _central_session = stack.register_session_with_central(AGENT_SESSION).await;
    let first_run = JoinedApprovalStack::wait_ready_router_run(&stack.core.link_bridge).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    announce_tool_call(&mut stack).await;
    let log = session_log_path(&stack);
    let mut person = stack.signin.client();
    ask_permission(&mut stack, 5001).await;
    let waiting = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    let private_ref = waiting[0].request_id.to_string();
    let open_waits = log_waits_until(&log, |waits| !waits.is_empty()).await;
    let central_before_restart = central_list(&waiting_at_central(&mut person).await, &[]);
    drop(person);

    // The first Router stops without answering or closing the wait, as a killed process does:
    // it is frozen in place while the restarted Router reopens the same log, whose startup
    // repair closes the open wait.
    let session_log_2 = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &log,
        stack.clock.clone(),
    )
    .await
    .unwrap();
    let repaired = log_waits_until(&log, |waits| {
        waits
            .iter()
            .all(|wait| wait.local_state != WaitLocalState::Open)
    })
    .await;
    let turn = stack.turn.0.hyphenated().to_string();
    assert_eq!(
        numbered_wait_events(&stack, &log).await,
        [
            (
                "approvalWaitOpened".to_owned(),
                private_ref.clone(),
                Some(turn.clone()),
                Some(TOOL_CALL.to_owned()),
                None,
            ),
            (
                "approvalWaitClosed".to_owned(),
                private_ref.clone(),
                Some(turn),
                Some(TOOL_CALL.to_owned()),
                Some(WaitCloseState::Interrupted),
            ),
        ],
        "the repair's close names the same turn and item as the open"
    );
    // Only now does the first Router's link go. Its late close of the wait is refused by the
    // log: nothing saved is rewritten.
    let dial = DialAddress::test_loopback(
        &stack
            .central
            .url(stack.central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    assert_eq!(stack.mac.system.close().await, CloseReport::Closed);
    let core_2 = compose_approval_core(
        stack.clock.clone(),
        ApprovalSessionRecord::default(),
        session_log_2,
        codex_router_host::ApprovalLogEffects::default(),
    );
    let bridge_2 = core_2.link_bridge.clone();
    let mac_2 = stack
        .enrolled
        .start_with_events(
            dial,
            stack.clock.clone(),
            Arc::new(KnownRecipient(stack.enrolled.address.session_id.clone())),
            move |events| events.with_approval_link(bridge_2),
        )
        .await;
    let second_run = JoinedApprovalStack::wait_ready_router_run(&core_2.link_bridge).await;
    let mut person = stack.signin.client();
    let waiting_after_restart = waiting_at_central(&mut person).await;
    let after_restart = SessionLogStore::open(&log)
        .await
        .unwrap()
        .approval_waits()
        .await
        .unwrap();

    assert_ne!(second_run, first_run);
    assert_eq!(open_waits.len(), 1);
    assert_eq!(
        repaired
            .iter()
            .map(|wait| (wait.private_ref.clone(), wait.local_state))
            .collect::<Vec<_>>(),
        [(private_ref.clone(), WaitLocalState::Interrupted)],
        "the repair closes the open wait as interrupted"
    );
    assert_eq!(
        after_restart, repaired,
        "the restarted Router raises nothing again and reopens no wait"
    );
    assert!(
        waiting_after_restart
            .iter()
            .all(|request| request == &private_ref),
        "no new request reaches Central after the restart: {waiting_after_restart:?}"
    );

    // Central still waiting while this Mac's wait closed: no longer waiting here.
    assert_eq!(
        merge_approval_view(&central_before_restart, &repaired),
        ApprovalView::Listed(vec![ApprovalViewEntry::NoLongerWaiting {
            private_ref: private_ref.clone()
        }])
    );

    drop(person);
    stack.client.shutdown().await;
    stack.signin.close().await;
    assert_eq!(mac_2.system.close().await, CloseReport::Closed);
    stack.central.close().await.unwrap();
}
