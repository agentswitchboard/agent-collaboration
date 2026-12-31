//! A session whose readiness check stalls takes only its share of the mark: the next session's
//! board notice is still handed in the same mark, and the next pass starts with the session
//! after the one the last pass started with (notices O2). A stalled direct session never
//! starves the board-notice pass: each pass has its own budget and they take turns going
//! first. An empty board notice is refused.

use router_clock::ClockNow as _;
use std::{
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use switchboard_machine_core_store::{BoardNoticeHandoff, InboxStore, MachineLocalStore};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_operator::CustodyOperatorEvent,
    custody_task::CustodyTaskEvent,
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
    recipient_inbox::InboxCustodyError,
};
use workspace_ids::SessionRef;

use super::{
    batch_limits::custody_with_store,
    batch_replay::{ScriptedBatchLane, new_admission},
    board_notice_fixtures::{
        MINUTE, OfferedNotice, ScriptedNoticePort, ScriptedSession, Steps, TO_FIRST_MARK,
        before_first_mark, board_offer, board_text, custody_over, direct_offer, inbox, keep,
        notice_offer, start, step, stop, until_board_steps, written,
    },
    inbox_custody::recipient_session,
};

const ALPHA_BOARD: &str = "019f0000-0000-7000-8000-0000000000b1";
const BRAVO_BOARD: &str = "019f0000-0000-7000-8000-0000000000b2";
const BRAVO_LATER: &str = "019f0000-0000-7000-8000-0000000000b3";
const EMPTY: &str = "019f0000-0000-7000-8000-0000000000b4";
const ALPHA_DIRECT: &str = "019f0000-0000-7000-8000-0000000000b5";
const ALPHA_WRITER_STALL: &str = "019f0000-0000-7000-8000-0000000000b6";
const CHARLIE_BOARD: &str = "019f0000-0000-7000-8000-0000000000b7";
const CORRUPT_BOARD: &str = "019f0000-0000-7000-8000-0000000000b8";
const BRAVO_DIRECT: &str = "019f0000-0000-7000-8000-0000000000b9";
/// Half a mark: with two sessions waiting, each lookup and readiness check gets this long.
const HALF_MARK: Duration = Duration::from_secs(30);

#[tokio::test]
async fn a_stalled_session_takes_only_its_share_and_the_next_session_is_served_in_the_mark() {
    // Arrange: alpha never says whether it can take input; bravo is ready, and alpha sorts first.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            board_offer(ALPHA_BOARD, "alpha", &clock),
            board_offer(BRAVO_BOARD, "bravo", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        (
            "alpha",
            vec![ScriptedSession::StallsReady, ScriptedSession::StallsReady],
        ),
        ("bravo", vec![written(&clock), written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: the first mark. Alpha's check runs out at half the mark, and bravo is served before
    // the mark ends.
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    port.wait_for_ready_calls(1).await;
    clock.advance(HALF_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, BRAVO_BOARD).is_none()).await;
    let served_at = clock.monotonic_now();
    // The next mark: bravo has a new notice, and the pass starts with bravo.
    keep(
        &database,
        &clock,
        vec![board_offer(BRAVO_LATER, "bravo", &clock)],
    )
    .await;
    clock.advance(MINUTE - HALF_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, BRAVO_LATER).is_none()).await;
    let order = port.ready_order();
    let offered = port.offered();
    let failures = stop(running).await;

    // Assert
    assert!(
        served_at.saturating_duration_since(mark) < MINUTE,
        "bravo was served inside the first mark"
    );
    assert_eq!(
        &order[..3],
        ["alpha", "bravo", "bravo"],
        "the second pass starts with bravo, after the first pass's alpha"
    );
    assert_eq!(
        offered,
        [
            OfferedNotice {
                session: "bravo".to_owned(),
                text: board_text(1),
                board_notices: vec![BRAVO_BOARD.parse().unwrap()],
            },
            OfferedNotice {
                session: "bravo".to_owned(),
                text: board_text(1),
                board_notices: vec![BRAVO_LATER.parse().unwrap()],
            },
        ]
    );
    let alpha = until_board_steps(&database, |_| true).await;
    assert_eq!(
        step(&alpha, ALPHA_BOARD),
        Some(switchboard_machine_core_store::BoardNoticeHandoff::Waiting),
        "the stalled session keeps its notice waiting"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn a_stalled_direct_session_never_starves_the_board_notice_pass() {
    // Arrange: alpha's only direct message waits on a readiness check that never answers;
    // bravo is ready for its board notices.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(ALPHA_DIRECT, "alpha"),
            board_offer(BRAVO_BOARD, "bravo", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("alpha", vec![ScriptedSession::StallsReady; 3]),
        ("bravo", vec![written(&clock), written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: the first mark runs the direct pass first, and alpha's check runs out halfway, so
    // the board pass still has the rest of the mark.
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    port.wait_for_ready_calls(1).await;
    clock.advance(HALF_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, BRAVO_BOARD).is_none()).await;
    let served_at = clock.monotonic_now();
    // The next mark runs the board pass first.
    keep(
        &database,
        &clock,
        vec![board_offer(BRAVO_LATER, "bravo", &clock)],
    )
    .await;
    clock.advance(MINUTE - HALF_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, BRAVO_LATER).is_none()).await;
    let order = port.ready_order();
    let offered = port.offered();
    let failures = stop(running).await;

    // Assert
    assert!(
        served_at.saturating_duration_since(mark) < MINUTE,
        "bravo was served inside the first mark despite alpha's stalled direct check"
    );
    assert_eq!(
        &order[..3],
        ["alpha", "bravo", "bravo"],
        "the direct pass went first in the first mark and the board pass in the next"
    );
    assert_eq!(
        offered,
        [BRAVO_BOARD, BRAVO_LATER].map(|notice| OfferedNotice {
            session: "bravo".to_owned(),
            text: board_text(1),
            board_notices: vec![notice.parse().unwrap()],
        })
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn an_empty_board_notice_is_refused_and_never_kept() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    let mut inbox = inbox(&database, &clock).await;

    // Act
    let empty = inbox
        .receive_offer(
            notice_offer(EMPTY, "reader", vec![], &clock),
            clock.utc_now(),
        )
        .await;

    // Assert
    assert!(
        matches!(empty, Err(InboxCustodyError::InvalidOffer)),
        "{empty:?}"
    );
    assert!(until_board_steps(&database, |_| true).await.is_empty());
}

#[tokio::test]
async fn a_stalled_writer_takes_only_its_share_and_the_next_session_is_served_in_the_mark() {
    // Arrange: alpha's readiness returns at once, but its offer writer never answers; bravo is
    // healthy and sorts after alpha.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            board_offer(ALPHA_BOARD, "alpha", &clock),
            board_offer(BRAVO_BOARD, "bravo", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("alpha", vec![ScriptedSession::NeverAnswers]),
        ("bravo", vec![written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: the first mark. Alpha's writer times out at its equal share (half the mark), settles
    // to NotKnown so it is never retried, and bravo is served inside the same mark.
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    port.wait_for_offers(1).await;
    clock.advance(HALF_MARK).unwrap();
    let steps = until_board_steps(&database, |steps| {
        step(steps, BRAVO_BOARD).is_none()
            && step(steps, ALPHA_BOARD) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    let served_at = clock.monotonic_now();
    let offered = port.offered();
    let failures = stop(running).await;

    // Assert
    assert!(
        served_at.saturating_duration_since(mark) < MINUTE,
        "bravo was served inside the first mark despite alpha's stalled offer writer"
    );
    assert_eq!(
        step(&steps, ALPHA_BOARD),
        Some(BoardNoticeHandoff::NotKnown)
    );
    assert_eq!(
        offered,
        [
            OfferedNotice {
                session: "alpha".to_owned(),
                text: board_text(1),
                board_notices: vec![ALPHA_BOARD.parse().unwrap()],
            },
            OfferedNotice {
                session: "bravo".to_owned(),
                text: board_text(1),
                board_notices: vec![BRAVO_BOARD.parse().unwrap()],
            },
        ]
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[expect(
    clippy::unwrap_used,
    reason = "The O2 baseline case corrupts one disposable SQLite inbox row to verify isolation."
)]
fn corrupt_board_notice_row(database: &Path, message_id: &str) {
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
        .unwrap();
    assert!(
        output.status.success(),
        "fixture SQLite failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "The fault isolation fixture must fail on any store error."
)]
async fn until_healthy_board_steps(
    database: &Path,
    expected_corrupt: usize,
    settled: impl Fn(&Steps) -> bool,
) -> (Steps, Vec<String>) {
    let mut store = InboxStore::new(MachineLocalStore::open(database).await.unwrap());
    super::wait_for_stored_handoff(
        &format!("healthy board notices to settle with {expected_corrupt} corrupt rows"),
        async || {
            let scan = store.scan_board_notice_handoffs().await.unwrap();
            let corrupt: Vec<String> = scan
                .corrupt_rows
                .iter()
                .map(|row| row.key.clone())
                .collect();
            let steps: Steps = scan
                .healthy
                .into_iter()
                .map(|row| (row.message_id.as_str().to_owned(), row.handoff))
                .collect();
            (steps, corrupt)
        },
        |(steps, corrupt)| corrupt.len() == expected_corrupt && settled(steps),
    )
    .await
}

#[tokio::test]
async fn faulted_multi_session_pass_matches_healthy_only_same_mark_baseline() {
    // 1. Healthy-only baseline: bravo and charlie receive their board notices in the first mark.
    let baseline_root = tempfile::tempdir().unwrap();
    let baseline_db = baseline_root.path().join("machine_local.sqlite");
    let baseline_clock = before_first_mark();
    keep(
        &baseline_db,
        &baseline_clock,
        vec![
            board_offer(BRAVO_BOARD, "bravo", &baseline_clock),
            board_offer(CHARLIE_BOARD, "charlie", &baseline_clock),
        ],
    )
    .await;
    let baseline_port = ScriptedNoticePort::new([
        ("bravo", vec![written(&baseline_clock)]),
        ("charlie", vec![written(&baseline_clock)]),
    ]);
    let baseline_running =
        start(custody_over(&baseline_db, &baseline_clock, baseline_port.clone()).await);
    baseline_clock.advance(TO_FIRST_MARK).unwrap();
    let baseline_mark = baseline_clock.monotonic_now();
    until_board_steps(&baseline_db, |steps| {
        step(steps, BRAVO_BOARD).is_none() && step(steps, CHARLIE_BOARD).is_none()
    })
    .await;
    let baseline_served_at = baseline_clock.monotonic_now();
    let baseline_offered = baseline_port.offered();
    let baseline_failures = stop(baseline_running).await;
    assert!(baseline_served_at.saturating_duration_since(baseline_mark) < MINUTE);
    assert!(baseline_failures.is_empty(), "{baseline_failures:?}");

    // 2. Faulted multi-session pass: a stalled direct session, a stalled board-ready session,
    // a stalled board-offer writer, AND a corrupt board-notice inbox row all sit ahead of
    // healthy bravo and charlie.
    let faulted_root = tempfile::tempdir().unwrap();
    let faulted_db = faulted_root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &faulted_db,
        &clock,
        vec![
            direct_offer(ALPHA_DIRECT, "alpha-direct"),
            board_offer(ALPHA_BOARD, "alpha-ready", &clock),
            board_offer(ALPHA_WRITER_STALL, "alpha-writer", &clock),
            board_offer(CORRUPT_BOARD, "corrupt-session", &clock),
            board_offer(BRAVO_BOARD, "bravo", &clock),
            board_offer(CHARLIE_BOARD, "charlie", &clock),
        ],
    )
    .await;
    corrupt_board_notice_row(&faulted_db, CORRUPT_BOARD);

    let port = ScriptedNoticePort::new([
        ("alpha-direct", vec![ScriptedSession::StallsReady]),
        ("alpha-ready", vec![ScriptedSession::StallsReady]),
        ("alpha-writer", vec![ScriptedSession::NeverAnswers]),
        ("bravo", vec![written(&clock)]),
        ("charlie", vec![written(&clock)]),
    ]);
    let mut running = start(custody_over(&faulted_db, &clock, port.clone()).await);

    // Act: first mark runs direct pass first (30s budget), then board pass (30s budget split
    // across 4 healthy waiting sessions: 7.5s for alpha-ready, 7.5s for alpha-writer, leaving
    // 15s for healthy bravo and charlie in the exact same first mark).
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    port.wait_for_ready_calls(1).await;
    clock.advance(HALF_MARK).unwrap();
    port.wait_for_ready_calls(2).await;
    clock.advance(Duration::from_millis(7_500)).unwrap();
    port.wait_for_offers(1).await;
    clock.advance(Duration::from_millis(7_500)).unwrap();
    let (steps, corrupt_keys) = until_healthy_board_steps(&faulted_db, 1, |steps| {
        step(steps, BRAVO_BOARD).is_none()
            && step(steps, CHARLIE_BOARD).is_none()
            && step(steps, ALPHA_WRITER_STALL) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    let served_at = clock.monotonic_now();
    let faulted_healthy_offers: Vec<OfferedNotice> = port
        .offered()
        .into_iter()
        .filter(|offer| offer.session == "bravo" || offer.session == "charlie")
        .collect();
    let mut operator_corrupt_reported = false;
    while let Ok(event) = running.events.try_recv() {
        if let CustodyTaskEvent::Operator(CustodyOperatorEvent::CorruptInboxRow(row)) = event
            && row.key == CORRUPT_BOARD
        {
            operator_corrupt_reported = true;
        }
    }
    let failures = stop(running).await;

    // Assert: identical healthy delivery in the exact same first eligible mark, with faults
    // and corrupt rows isolated.
    assert!(
        served_at.saturating_duration_since(mark) < MINUTE,
        "bravo and charlie were served inside the same first mark despite four concurrent faults"
    );
    assert_eq!(
        faulted_healthy_offers, baseline_offered,
        "faulted multi-session pass must deliver the exact same healthy notices as the healthy-only baseline"
    );
    assert_eq!(step(&steps, ALPHA_BOARD), Some(BoardNoticeHandoff::Waiting));
    assert_eq!(
        step(&steps, ALPHA_WRITER_STALL),
        Some(BoardNoticeHandoff::NotKnown)
    );
    assert_eq!(corrupt_keys, vec![CORRUPT_BOARD.to_owned()]);
    assert!(
        operator_corrupt_reported,
        "corrupt inbox row must surface on the operator diagnostic path"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

/// Port where `alpha`'s `ready()` consumes `ready_delay` before returning a writer that records
/// `ClaimedNotice::not_after()` and stalls forever, while `bravo` accepts immediately.
struct SlowReadyStalledOfferPort {
    clock: Arc<ManualClock>,
    ready_delay: Duration,
    alpha_not_after: Arc<Mutex<Option<ClockInstant>>>,
    bravo_offered: Arc<Mutex<Vec<OfferedNotice>>>,
    alpha_ready_entered: tokio::sync::watch::Sender<bool>,
    alpha_offer_entered: tokio::sync::watch::Sender<bool>,
}

struct RecordingRun {
    stall: bool,
    clock: Arc<ManualClock>,
    not_after: Arc<Mutex<Option<ClockInstant>>>,
    bravo_offered: Arc<Mutex<Vec<OfferedNotice>>>,
    offer_entered: tokio::sync::watch::Sender<bool>,
}

#[expect(
    clippy::unwrap_used,
    reason = "Recording test port fails loudly on mutex poison."
)]
impl ManagedNoticeRun for RecordingRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        if self.stall {
            *self.not_after.lock().unwrap() = Some(notice.not_after());
            let _ = self.offer_entered.send(true);
            return Box::pin(std::future::pending());
        }
        let taken_at = self.clock.utc_now();
        notice.while_live(|| {
            self.bravo_offered.lock().unwrap().push(OfferedNotice {
                session: notice.target().session_id.as_str().to_owned(),
                text: notice.text(),
                board_notices: notice.board_notices().to_vec(),
            });
        });
        Box::pin(async move { NoticeWriteOutcome::Written { taken_at } })
    }
}

impl ManagedNoticePort for SlowReadyStalledOfferPort {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let session = target.session_id.as_str().to_owned();
        let clock = self.clock.clone();
        let delay = self.ready_delay;
        let not_after = self.alpha_not_after.clone();
        let bravo_offered = self.bravo_offered.clone();
        let ready_entered = self.alpha_ready_entered.clone();
        let offer_entered = self.alpha_offer_entered.clone();
        Box::pin(async move {
            if session == "alpha" {
                let wake_at = clock.monotonic_now().after(delay);
                let _ = ready_entered.send(true);
                clock.sleep_until(wake_at).await;
                return Ok(Box::new(RecordingRun {
                    stall: true,
                    clock,
                    not_after,
                    bravo_offered,
                    offer_entered,
                }) as Box<dyn ManagedNoticeRun>);
            }
            Ok(Box::new(RecordingRun {
                stall: false,
                clock,
                not_after,
                bravo_offered,
                offer_entered,
            }) as Box<dyn ManagedNoticeRun>)
        })
    }
}

#[tokio::test]
async fn a_slow_ready_plus_stalled_offer_shares_one_visit_deadline_and_fences_claimed_notice() {
    // Regression guard: a slow ready() (20s) followed by a stalled offer() MUST share the
    // single equal-share visit_deadline (30s total from mark, NOT 20s + 20s = 40s), AND
    // ClaimedNotice.not_after() MUST equal that exact 30s visit_deadline (not the 60s pass end).
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            board_offer(ALPHA_BOARD, "alpha", &clock),
            board_offer(BRAVO_BOARD, "bravo", &clock),
        ],
    )
    .await;
    let alpha_not_after = Arc::new(Mutex::new(None));
    let bravo_offered = Arc::new(Mutex::new(Vec::new()));
    let (ready_tx, mut ready_rx) = tokio::sync::watch::channel(false);
    let (offer_tx, mut offer_rx) = tokio::sync::watch::channel(false);
    let port = Arc::new(SlowReadyStalledOfferPort {
        clock: clock.clone(),
        ready_delay: Duration::from_secs(20),
        alpha_not_after: alpha_not_after.clone(),
        bravo_offered: bravo_offered.clone(),
        alpha_ready_entered: ready_tx,
        alpha_offer_entered: offer_tx,
    });
    let machine = recipient_session().machine_id;
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    let custody: CustodyLink =
        custody_with_store(&database, lane, clock.clone(), clock.clone(), machine)
            .await
            .with_notice_port(port);
    let running = start(custody);

    // Act: enter the first mark. Alpha spends 20s in ready(), then enters offer().
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    ready_rx.wait_for(|&entered| entered).await.unwrap();
    clock.advance(Duration::from_secs(20)).unwrap();
    offer_rx.wait_for(|&entered| entered).await.unwrap();

    // Advancing only 10s more reaches the exact 30s shared visit_deadline -> alpha times out to
    // NotKnown and bravo is served immediately at mark + 30s!
    clock.advance(Duration::from_secs(10)).unwrap();
    let steps = until_board_steps(&database, |steps| {
        step(steps, BRAVO_BOARD).is_none()
            && step(steps, ALPHA_BOARD) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    let served_at = clock.monotonic_now();
    let failures = stop(running).await;

    assert_eq!(
        *alpha_not_after.lock().unwrap(),
        Some(mark.after(HALF_MARK)),
        "ClaimedNotice.not_after() must carry the exact shared 30s visit_deadline, not pass end"
    );
    assert_eq!(
        served_at.saturating_duration_since(mark),
        HALF_MARK,
        "bravo must be served at exact mark + 30s without inflating alpha's offer budget"
    );
    assert_eq!(
        step(&steps, ALPHA_BOARD),
        Some(BoardNoticeHandoff::NotKnown)
    );
    assert_eq!(
        *bravo_offered.lock().unwrap(),
        vec![OfferedNotice {
            session: "bravo".to_owned(),
            text: board_text(1),
            board_notices: vec![BRAVO_BOARD.parse().unwrap()],
        }]
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn a_stalled_direct_writer_takes_only_its_share_and_the_next_direct_session_is_served_in_the_mark()
 {
    // Regression guard for the direct handover path (`handover_task.rs`): alpha's direct offer
    // writer stalls forever after ready() returns; bravo's direct message is still served inside
    // the exact same first mark.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(ALPHA_DIRECT, "alpha"),
            direct_offer(BRAVO_DIRECT, "bravo"),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("alpha", vec![ScriptedSession::NeverAnswers]),
        ("bravo", vec![written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    port.wait_for_offers(1).await;
    clock.advance(HALF_MARK).unwrap();
    let offered = port.wait_for_offers(2).await;
    let served_at = clock.monotonic_now();
    let failures = stop(running).await;

    assert!(
        served_at.saturating_duration_since(mark) < MINUTE,
        "bravo's direct notice must be served in the same mark despite alpha's stalled direct writer"
    );
    assert_eq!(
        offered
            .iter()
            .map(|notice| notice.session.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "bravo"]
    );
    assert!(failures.is_empty(), "{failures:?}");
}
