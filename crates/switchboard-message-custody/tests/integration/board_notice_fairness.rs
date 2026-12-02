//! A session whose readiness check stalls takes only its share of the mark: the next session's
//! board notice is still handed in the same mark, and the next pass starts with the session
//! after the one the last pass started with (notices O2). A stalled direct session never
//! starves the board-notice pass: each pass has its own budget and they take turns going
//! first. An empty board notice is refused.

use std::time::Duration;

use router_clock::RuntimeClock;
use switchboard_message_custody::recipient_inbox::InboxCustodyError;

use super::board_notice_fixtures::{
    MINUTE, OfferedNotice, ScriptedNoticePort, ScriptedSession, TO_FIRST_MARK, before_first_mark,
    board_offer, board_text, custody_over, direct_offer, inbox, keep, notice_offer, start, step,
    stop, until_board_steps, written,
};

const ALPHA_BOARD: &str = "019f0000-0000-7000-8000-0000000000b1";
const BRAVO_BOARD: &str = "019f0000-0000-7000-8000-0000000000b2";
const BRAVO_LATER: &str = "019f0000-0000-7000-8000-0000000000b3";
const EMPTY: &str = "019f0000-0000-7000-8000-0000000000b4";
const ALPHA_DIRECT: &str = "019f0000-0000-7000-8000-0000000000b5";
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
