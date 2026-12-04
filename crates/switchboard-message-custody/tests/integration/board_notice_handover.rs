//! Kept board notices reach a ready session as one notice, at most once; and one session's
//! failure is reported while every other session is still served in the same mark (notices O2).

use router_clock::RuntimeClock;
use switchboard_machine_core_store::{
    BoardNoticeHandoff, DirectHandoff, InboxStore, MachineLocalStore,
};
use switchboard_message_custody::handover::{NoticeUncertainty, NoticeWriteOutcome};
use switchboard_message_custody::handover_notice::NoticeDeferred;

use super::board_notice_fixtures::{
    MINUTE, OfferedNotice, ScriptedNoticePort, ScriptedSession, TO_FIRST_MARK, before_first_mark,
    board_offer, board_text, custody_over, direct_offer, keep, start, step, stop,
    until_board_steps, written,
};

const FIRST: &str = "019f0000-0000-7000-8000-0000000000d1";
const SECOND: &str = "019f0000-0000-7000-8000-0000000000d2";
const LATER: &str = "019f0000-0000-7000-8000-0000000000d3";

#[tokio::test]
async fn kept_board_notices_reach_a_ready_session_once_as_one_notice() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            board_offer(FIRST, "reader", &clock),
            board_offer(SECOND, "reader", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        ("reader", vec![written(&clock)]),
        ("other", vec![written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: the first mark hands both notices; at the next mark only a new notice is offered.
    clock.advance(TO_FIRST_MARK).unwrap();
    let first_mark = port.wait_for_offers(1).await;
    until_board_steps(&database, Vec::is_empty).await;
    keep(&database, &clock, vec![board_offer(LATER, "other", &clock)]).await;
    clock.advance(MINUTE).unwrap();
    port.wait_for_offers(2).await;
    until_board_steps(&database, Vec::is_empty).await;
    let failures = stop(running).await;

    // Assert
    assert_eq!(
        first_mark,
        [OfferedNotice {
            session: "reader".to_owned(),
            text: board_text(2),
            board_notices: vec![FIRST.parse().unwrap(), SECOND.parse().unwrap()],
        }]
    );
    assert_eq!(
        port.offered().get(1).map(|offer| offer.session.as_str()),
        Some("other")
    );
    assert_eq!(
        port.ready_calls(),
        2,
        "the handed notices are never offered again"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn a_write_interrupted_by_a_restart_is_not_known_and_never_offered_again() {
    // Arrange: the Router stops while the session writer holds the claimed notice.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![board_offer(FIRST, "reader", &clock)],
    )
    .await;
    let first_run = ScriptedNoticePort::new([("reader", vec![ScriptedSession::NeverAnswers])]);
    let running = start(custody_over(&database, &clock, first_run.clone()).await);
    clock.advance(TO_FIRST_MARK).unwrap();
    first_run.wait_for_offers(1).await;
    until_board_steps(&database, |steps| {
        matches!(step(steps, FIRST), Some(BoardNoticeHandoff::Writing { .. }))
    })
    .await;
    stop(running).await;
    keep(
        &database,
        &clock,
        vec![board_offer(LATER, "reader", &clock)],
    )
    .await;
    let second_run = ScriptedNoticePort::new([("reader", vec![written(&clock)])]);

    // Act: the restarted custody unit recovers, then reaches the next mark.
    let running = start(custody_over(&database, &clock, second_run.clone()).await);
    clock.advance(MINUTE).unwrap();
    second_run.wait_for_offers(1).await;
    let steps = until_board_steps(&database, |steps| step(steps, LATER).is_none()).await;
    let failures = stop(running).await;

    // Assert
    assert_eq!(
        steps,
        [(FIRST.to_owned(), BoardNoticeHandoff::NotKnown)],
        "the interrupted write is recorded as not known"
    );
    assert_eq!(
        second_run.offered(),
        [OfferedNotice {
            session: "reader".to_owned(),
            text: board_text(1),
            board_notices: vec![LATER.parse().unwrap()],
        }],
        "the restarted unit hands only the later notice"
    );
    assert_eq!(second_run.ready_calls(), 1);
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn an_uncertain_write_is_never_retried_and_a_busy_session_is_offered_at_the_next_mark() {
    // Arrange
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            board_offer(FIRST, "uncertain", &clock),
            board_offer(SECOND, "busy", &clock),
        ],
    )
    .await;
    let port = ScriptedNoticePort::new([
        (
            "uncertain",
            vec![ScriptedSession::Takes(NoticeWriteOutcome::NotKnown(
                NoticeUncertainty::WriterOutcomeLost,
            ))],
        ),
        (
            "busy",
            vec![
                ScriptedSession::NotReady(NoticeDeferred::WaitingForSession),
                written(&clock),
            ],
        ),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act
    clock.advance(TO_FIRST_MARK).unwrap();
    port.wait_for_ready_calls(2).await;
    let first_mark = until_board_steps(&database, |steps| {
        step(steps, FIRST) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    clock.advance(MINUTE).unwrap();
    port.wait_for_offers(2).await;
    let second_mark = until_board_steps(&database, |steps| step(steps, SECOND).is_none()).await;
    let failures = stop(running).await;

    // Assert
    assert_eq!(
        first_mark,
        [
            (FIRST.to_owned(), BoardNoticeHandoff::NotKnown),
            (SECOND.to_owned(), BoardNoticeHandoff::Waiting),
        ],
        "the busy session keeps its notice waiting"
    );
    assert_eq!(
        second_mark,
        [(FIRST.to_owned(), BoardNoticeHandoff::NotKnown)]
    );
    assert_eq!(
        port.ready_calls(),
        3,
        "the uncertain notice is never offered again"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

const ALPHA_DIRECT: &str = "019f0000-0000-7000-8000-0000000000c1";
const BRAVO_DIRECT: &str = "019f0000-0000-7000-8000-0000000000c2";
const ALPHA_BOARD: &str = "019f0000-0000-7000-8000-0000000000c3";
const BRAVO_BOARD: &str = "019f0000-0000-7000-8000-0000000000c4";

#[tokio::test]
async fn one_session_s_failure_is_reported_and_the_next_session_is_served_in_the_same_mark() {
    // Arrange: alpha's writer reports a take after its message's cutoff, which custody
    // refuses; bravo comes after alpha in the pass.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![
            direct_offer(ALPHA_DIRECT, "alpha"),
            direct_offer(BRAVO_DIRECT, "bravo"),
            board_offer(ALPHA_BOARD, "alpha", &clock),
            board_offer(BRAVO_BOARD, "bravo", &clock),
        ],
    )
    .await;
    let after_cutoff = ScriptedSession::Takes(NoticeWriteOutcome::Written {
        taken_at: clock.utc_now() + chrono::Duration::days(1),
    });
    let port = ScriptedNoticePort::new([
        ("alpha", vec![after_cutoff, written(&clock)]),
        ("bravo", vec![written(&clock), written(&clock)]),
    ]);
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: one mark, and no other. The board pass follows the direct pass in the same mark, so
    // once both board notices are handed the direct pass has finished.
    clock.advance(TO_FIRST_MARK).unwrap();
    port.wait_for_offers(4).await;
    until_board_steps(&database, Vec::is_empty).await;
    let offered = port.offered();
    let failures = stop(running).await;
    let mut store = InboxStore::new(MachineLocalStore::open(&database).await.unwrap());
    let scan = store.scan_direct_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
    let direct = scan.healthy;

    // Assert
    assert_eq!(
        offered
            .iter()
            .map(|offer| offer.session.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "bravo", "alpha", "bravo"],
        "after alpha's failure, bravo's message and both sessions' board notices are offered"
    );
    assert_eq!(
        failures.len(),
        1,
        "alpha's failure is reported once: {failures:?}"
    );
    let handoff = |message: &str| {
        direct
            .iter()
            .find(|row| row.message_id.as_str() == message)
            .map(|row| row.handoff)
    };
    assert!(
        matches!(handoff(BRAVO_DIRECT), Some(DirectHandoff::Seen { .. })),
        "bravo was told in the same mark: {direct:?}"
    );
    assert!(
        matches!(handoff(ALPHA_DIRECT), Some(DirectHandoff::Writing { .. })),
        "alpha's refused write stays claimed for restart recovery: {direct:?}"
    );
}
