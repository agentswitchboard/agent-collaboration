//! Link and session-log observations for the joined custody scenarios.
use router_clock::ClockNow as _;

use super::*;

/// Text only the offer and the answer carry; none of it may reach the session log.
pub(super) const OFFER_TEXT: [&str; 3] = [
    "v26-offer-option-allow",
    "V26 offered allow label",
    "V26 offered tool title",
];

/// The agent's own id for the tool call the wait is about: the wait's item in the log (R49).
pub(super) const TOOL_CALL: &str = "v26-tool-call";

pub(super) fn session_log_path(stack: &JoinedApprovalStack) -> PathBuf {
    stack.central.root_path().join("mac-session-log.sqlite")
}

pub(super) async fn announce_tool_call(stack: &mut JoinedApprovalStack) {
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

pub(super) async fn ask_permission(stack: &mut JoinedApprovalStack, id: u64) {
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

pub(super) async fn waiting_at_central(person: &mut PersonLinkClient) -> Vec<String> {
    let ApprovalListReply::Page { items, .. } = person
        .list_approvals(ApprovalListFilter::Waiting)
        .await
        .unwrap();
    items
        .into_iter()
        .map(|item| item.request_id().to_string())
        .collect()
}

pub(super) fn central_list(waiting: &[String], decided: &[String]) -> CentralApprovalList {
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
pub(super) fn pending_from_log_alone(waits: &[StoredApprovalWait]) -> Vec<String> {
    waits
        .iter()
        .filter(|wait| wait.local_state == WaitLocalState::Open)
        .map(|wait| wait.private_ref.clone())
        .collect()
}

pub(super) fn pending_in(view: &ApprovalView) -> Vec<String> {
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
pub(super) async fn log_waits_until(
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

pub(super) fn assert_offer_text_never_saved(log: &std::path::Path) {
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
pub(super) type WaitEventRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<WaitCloseState>,
);

/// The session's numbered approval-wait events, read back through a separate connection.
pub(super) async fn numbered_wait_events(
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
            | SessionLogEventPayload::AccountStateChanged { .. }
            | SessionLogEventPayload::TitleChanged { .. }
            | SessionLogEventPayload::Forked { .. } => None,
        })
        .collect()
}

/// The wait's saved local state, read through a separate read-only connection.
pub(super) async fn saved_wait_state(
    log: &std::path::Path,
    private_ref: &str,
) -> Option<WaitLocalState> {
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
pub(super) type RaisesAtBridge = Arc<std::sync::Mutex<Vec<(String, Option<WaitLocalState>)>>>;

pub(super) fn observe_raises_at_bridge(
    stack: &JoinedApprovalStack,
    log: &std::path::Path,
) -> RaisesAtBridge {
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

/// How long, on the test clock, the Mac gets to redial once Central serves again.
pub(super) const REDIAL_BUDGET: std::time::Duration = std::time::Duration::from_mins(2);
/// How many times one restore looks at a link that came to rest without a live bridge.
pub(super) const REDIAL_LOOKS: usize = 480;
/// How many yields one bounded wait for the link spends before giving up.
pub(super) const LINK_YIELDS: usize = 20_000;

/// Central's machine link goes down as an outage would; returns once the bridge has seen the
/// live connection go (a lost connection, not an ended enrollment).
pub(super) async fn drop_link(stack: &mut JoinedApprovalStack) {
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

/// Central serves the link again; waits until the link driver is at rest before advancing the
/// manual clock to any parked retry instant, so the clock never moves while the Mac is dialing or
/// handshaking.
pub(super) async fn restore_link(
    stack: &mut JoinedApprovalStack,
    run_before: &workspace_ids::RouterRunId,
) {
    stack.central.resume_link().await.unwrap();
    let resumed_at = stack.clock.monotonic_now();
    let mut restored = None;
    for _ in 0..REDIAL_LOOKS {
        if let Some(run) = stack.core.link_bridge.current_router_run() {
            restored = Some(run);
            break;
        }
        crate::joined_board_stack::wait_mac_link_at_rest(&stack.clock, &stack.mac).await;
        let driver = *stack.mac.driver_waits.borrow();
        let now = stack.clock.monotonic_now();
        match driver {
            switchboard_message_system::test_support::DriverWait::SocketlessRetry { until }
            | switchboard_message_system::test_support::DriverWait::RegistrationRetry { until }
                if until > now =>
            {
                stack
                    .clock
                    .advance(until.saturating_duration_since(now))
                    .unwrap();
            }
            switchboard_message_system::test_support::DriverWait::Idle
            | switchboard_message_system::test_support::DriverWait::Busy
            | switchboard_message_system::test_support::DriverWait::SocketlessRetry { .. }
            | switchboard_message_system::test_support::DriverWait::RegistrationRetry { .. } => {
                for _ in 0..LINK_YIELDS {
                    restored = stack.core.link_bridge.current_router_run();
                    if restored.is_some() {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                if restored.is_some() {
                    break;
                }
            }
        }
    }
    assert_eq!(
        restored.as_ref(),
        Some(run_before),
        "the Mac redials and keeps the Router run"
    );
    let took = stack
        .clock
        .monotonic_now()
        .saturating_duration_since(resumed_at);
    assert!(
        took <= REDIAL_BUDGET,
        "the Mac took {took:?} of test time to redial, more than {REDIAL_BUDGET:?}"
    );
}

pub(super) async fn reply_to(stack: &mut JoinedApprovalStack, id: u64) -> Value {
    let reply = stack.agent.read().await;
    assert_eq!(reply["id"], id, "{reply}");
    reply
}
