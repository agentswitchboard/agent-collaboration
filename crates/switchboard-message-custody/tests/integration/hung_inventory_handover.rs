//! When one session inventory hangs during a handover mark, recipient lookup takes at most
//! half of what each visit has left, leaving the other half for readiness and delivery so
//! direct messages and board notices for known sessions of other programs still arrive in
//! the same mark. When all lists are readable, delivery proceeds immediately at the mark.

use std::{
    future::{pending, ready},
    path::Path,
    sync::Arc,
    time::Duration,
};

use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use switchboard_machine_core_store::{DirectHandoff, InboxStore, MachineLocalStore};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
    recipient_sessions::{
        CombinedRecipientSessionDirectory, InventoryRead, RecipientSessionDirectory,
        RecipientSessionSources, SessionId, SessionInventory, SessionInventoryAnswer,
        SessionInventoryPart, SessionInventorySource,
    },
};
use tokio::sync::watch;

use super::{
    batch_replay::{NoFlushJitter, ScriptedBatchLane, new_admission},
    board_notice_fixtures::{
        MINUTE, OfferedNotice, ScriptedNoticePort, TO_FIRST_MARK, before_first_mark, board_offer,
        board_text, direct_offer, keep, start, step, stop, until_board_steps, written,
    },
    fixture_session_proof::fixture_session_proof,
    inbox_custody::recipient_session,
    outbox_timing::open_outbox,
};

const CLAUDE_DIRECT: &str = "019f0000-0000-7000-8000-00000000d101";
const CLAUDE_BOARD: &str = "019f0000-0000-7000-8000-00000000d102";
const AGY_DIRECT: &str = "019f0000-0000-7000-8000-00000000d201";
const AGY_BOARD: &str = "019f0000-0000-7000-8000-00000000d202";

struct FixedInventory {
    source: SessionInventorySource,
    known: Option<&'static str>,
}

impl SessionInventory for FixedInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> InventoryRead<'lookup> {
        let count = usize::from(self.known == Some(session_id.as_str()));
        Box::pin(ready(SessionInventoryAnswer::Complete(count)))
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        _deadline: Option<ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        vec![SessionInventoryPart {
            source: self.source,
            observed: SessionInventoryAnswer::AtLeast(0),
            read: self.lookup_session(session_id),
        }]
    }
}

/// A Codex inventory that never answers and reports each lookup's deadline as it starts.
struct HungCodexInventory {
    started: watch::Sender<(usize, Option<ClockInstant>)>,
}

impl HungCodexInventory {
    fn new() -> (Arc<Self>, watch::Receiver<(usize, Option<ClockInstant>)>) {
        let (started, rx) = watch::channel((0, None));
        (Arc::new(Self { started }), rx)
    }
}

impl SessionInventory for HungCodexInventory {
    fn lookup_session<'lookup>(&'lookup self, _: &'lookup SessionId) -> InventoryRead<'lookup> {
        Box::pin(pending())
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
        deadline: Option<ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        self.started.send_modify(|state| {
            state.0 += 1;
            state.1 = deadline;
        });
        vec![SessionInventoryPart {
            source: SessionInventorySource::CodexCatalog,
            observed: SessionInventoryAnswer::AtLeast(0),
            read: Box::pin(pending()),
        }]
    }
}

async fn custody_with_directory(
    database: &Path,
    clock: &Arc<ManualClock>,
    directory: Arc<dyn RecipientSessionDirectory>,
    port: Arc<ScriptedNoticePort>,
) -> Result<CustodyLink, String> {
    let machine = recipient_session().machine_id;
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    let outbox = OutboxWork::new(Box::new(open_outbox(database).await), clock.clone())
        .with_session_proof(fixture_session_proof());
    let store = MachineLocalStore::open(database)
        .await
        .map_err(|err| err.to_string())?;
    let inbox = RecipientInbox::new(InboxStore::new(store), machine, directory, clock.clone());
    Ok(
        CustodyLink::new(lane, clock.clone(), Arc::new(NoFlushJitter), outbox, inbox)
            .with_notice_port(port),
    )
}

fn directory_with_codex(codex: Arc<dyn SessionInventory>) -> Arc<dyn RecipientSessionDirectory> {
    Arc::new(CombinedRecipientSessionDirectory::new(
        RecipientSessionSources {
            codex,
            managed_providers: Arc::new(FixedInventory {
                source: SessionInventorySource::ManagedClaude,
                known: None,
            }),
            claude_terminal: Arc::new(FixedInventory {
                source: SessionInventorySource::ClaudeTerminal,
                known: Some("claude-alpha"),
            }),
            antigravity_cli: Arc::new(FixedInventory {
                source: SessionInventorySource::AntigravityCli,
                known: Some("agy-bravo"),
            }),
        },
    ))
}

async fn verify_all_direct_and_board_delivered(
    database: &Path,
    offered: &[OfferedNotice],
) -> Result<(), String> {
    if offered.len() != 4 {
        return Err(format!("expected 2 direct + 2 board offers: {offered:?}"));
    }
    for (session, expected_board) in [("agy-bravo", AGY_BOARD), ("claude-alpha", CLAUDE_BOARD)] {
        if !offered
            .iter()
            .any(|notice| notice.session == session && notice.board_notices.is_empty())
        {
            return Err(format!("missing direct notice for {session}: {offered:?}"));
        }
        let expected_id: workspace_ids::MessageId =
            expected_board.parse().map_err(|err| format!("{err:?}"))?;
        if !offered.iter().any(|notice| {
            notice.session == session
                && notice.text == board_text(1)
                && notice.board_notices.as_slice() == std::slice::from_ref(&expected_id)
        }) {
            return Err(format!("missing board notice for {session}: {offered:?}"));
        }
    }
    let board_steps = until_board_steps(database, |steps| {
        step(steps, CLAUDE_BOARD).is_none() && step(steps, AGY_BOARD).is_none()
    })
    .await;
    if !board_steps.is_empty() {
        return Err(format!("board notices left unsettled: {board_steps:?}"));
    }
    let store = MachineLocalStore::open(database)
        .await
        .map_err(|err| err.to_string())?;
    let mut store = InboxStore::new(store);
    let waiting_direct = super::wait_for_stored_handoff(
        "direct handoffs to finish",
        async || {
            let Ok(scan) = store.scan_direct_handoffs().await else {
                return Err("scan_direct_handoffs failed".to_owned());
            };
            if !scan.corrupt_rows.is_empty() {
                return Err(format!("corrupt direct rows: {:?}", scan.corrupt_rows));
            }
            Ok(scan
                .healthy
                .into_iter()
                .filter(|row| row.handoff == DirectHandoff::Waiting)
                .count())
        },
        |count| !matches!(count, Ok(n) if *n > 0),
    )
    .await?;
    if waiting_direct != 0 {
        return Err(format!(
            "expected 0 waiting direct rows, got {waiting_direct}"
        ));
    }
    Ok(())
}

#[tokio::test]
async fn hung_codex_list_still_delivers_direct_and_board_notices_at_the_mark() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(CLAUDE_DIRECT, "claude-alpha"),
            direct_offer(AGY_DIRECT, "agy-bravo"),
            board_offer(CLAUDE_BOARD, "claude-alpha", &clock),
            board_offer(AGY_BOARD, "agy-bravo", &clock),
        ],
    )
    .await;
    let (codex, mut started) = HungCodexInventory::new();
    let directory = directory_with_codex(codex);
    let port = ScriptedNoticePort::new([
        ("claude-alpha", vec![written(&clock), written(&clock)]),
        ("agy-bravo", vec![written(&clock), written(&clock)]),
    ]);
    let running = start(
        custody_with_directory(&database, &clock, directory, port.clone())
            .await
            .unwrap(),
    );

    // Enter the first mark. Each of the 4 visits (2 direct + 2 board) hits its half-visit
    // lookup deadline, receives KnownOnce from the other program's list, and delivers in
    // the remaining half of that visit — all inside the same mark.
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    for visit in 1..=4 {
        let (_, lookup_deadline) = *started
            .wait_for(|&(count, _)| count >= visit)
            .await
            .unwrap();
        let lookup_deadline = lookup_deadline.expect("handover lookup must supply a deadline");
        let step = lookup_deadline.saturating_duration_since(clock.monotonic_now());
        assert!(
            step > Duration::ZERO,
            "visit {visit} must receive a positive lookup share"
        );
        clock.advance(step).unwrap();
        port.wait_for_offers(visit).await;
    }
    let served_at = clock.monotonic_now();
    let offered = port.offered();
    let failures = stop(running).await;

    assert!(
        served_at.saturating_duration_since(mark) < MINUTE,
        "all 4 notices must arrive inside the same mark despite hung Codex list (elapsed: {:?})",
        served_at.saturating_duration_since(mark)
    );
    verify_all_direct_and_board_delivered(&database, &offered)
        .await
        .unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn all_lists_readable_delivers_direct_and_board_notices_immediately_at_the_mark() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(CLAUDE_DIRECT, "claude-alpha"),
            direct_offer(AGY_DIRECT, "agy-bravo"),
            board_offer(CLAUDE_BOARD, "claude-alpha", &clock),
            board_offer(AGY_BOARD, "agy-bravo", &clock),
        ],
    )
    .await;
    let directory = directory_with_codex(Arc::new(FixedInventory {
        source: SessionInventorySource::CodexCatalog,
        known: None,
    }));
    let port = ScriptedNoticePort::new([
        ("claude-alpha", vec![written(&clock), written(&clock)]),
        ("agy-bravo", vec![written(&clock), written(&clock)]),
    ]);
    let running = start(
        custody_with_directory(&database, &clock, directory, port.clone())
            .await
            .unwrap(),
    );

    // With all lists readable, all 4 notices arrive immediately at the mark with zero
    // additional clock advancement.
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    let offered = port.wait_for_offers(4).await;
    let served_at = clock.monotonic_now();
    let failures = stop(running).await;

    assert_eq!(
        served_at.saturating_duration_since(mark),
        Duration::ZERO,
        "readable lists must deliver immediately at the mark"
    );
    verify_all_direct_and_board_delivered(&database, &offered)
        .await
        .unwrap();
    assert!(failures.is_empty(), "{failures:?}");
}
