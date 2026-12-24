//! `N4` — a person's rename through the Router is never replaced at Central by a title the
//! session's provider gives: not while the rename is still owed, not once Central stored it,
//! and not after a Router restart on the same session log. The renames go through the real
//! command owner and log; the provider titles go to the producer the Host composed.
//!
//! Waits are bounded by attempts, never by wall-clock time.

use std::{sync::Arc, time::Duration};

use fleet_identity_protocol::SessionTitle;
use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{SESSION_TITLE_MAX_BYTES, validate_session_title};
use switchboard_session_payloads::CommandRefusalCode;

use super::router_title_central_fixture::{
    scheduler_turns, stored, title_producer, until_no_title_lane, untitled,
};
use super::router_title_fence_fixture::{FencedSession, HeldOwnerAnswer};
use super::router_title_run_fixture::RouterRun;

const RENAMED: &str = "Named by a person";
const RENAMED_AGAIN: &str = "Named again by a person";
const PROVIDER_TITLE: &str = "Named by the harness";
const LATER_PROVIDER_TITLE: &str = "Named later by the harness";
const RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e02";
const SECOND_RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e05";
const RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e03";
const SECOND_RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e04";
const THIRD_RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e06";
const FOURTH_RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e07";
/// Scheduler turns a held title is watched for before it counts as held.
const HELD_TITLE_TURNS: usize = 10_000;
/// More than the longest a lane holds a title before asking again who names the session.
const PAST_OWNER_RETRY: Duration = Duration::from_secs(2);

/// More than the longest a publisher waits for Central to settle its title.
const PAST_CALL_BUDGET: Duration = Duration::from_secs(16);

/// Wrong behavior rejected: a provider title seen while a rename is still owed takes the
/// rename's place in the lane, or one seen after Central stored the rename replaces it there;
/// or the fence also refuses the person's next rename. The title number proves how many
/// updates Central applied.
#[tokio::test]
async fn a_provider_title_replaces_a_rename_neither_in_flight_nor_after_central_stored_it() {
    // Arrange: Central's link is down, so the rename's title stays in its lane.
    let mut session = FencedSession::start(
        "router-title-fence-live",
        "019f0000-0000-7000-8000-00000000d160",
    )
    .await;
    let run = session.first_run().await;
    session.fixture.take_link_down().await;
    session.rename(&run, RENAME_REQUEST, RENAMED).await;
    let producer = title_producer(&run.supervisor);
    assert!(producer.has_title_lane(&session.target), "still in flight");

    // Act 1: the harness names the session, then Central comes back.
    producer
        .observe_provider_title(&session.target, Some(PROVIDER_TITLE))
        .unwrap();
    session.fixture.bring_link_up().await;
    until_no_title_lane(producer, &session.target).await;
    let after_in_flight = session.title_at_central().await;

    // Act 2: the harness names it again once the rename is settled.
    session.provider_names(&run, LATER_PROVIDER_TITLE).await;
    let after_settled = session.title_at_central().await;

    // Act 3: the person renames it again.
    session
        .rename(&run, SECOND_RENAME_REQUEST, RENAMED_AGAIN)
        .await;
    let after_second_rename = session.title_at_central().await;
    run.stop().await;

    // Assert
    assert_eq!(after_in_flight, stored(RENAMED, 1));
    assert_eq!(after_settled, stored(RENAMED, 1));
    assert_eq!(after_second_rename, stored(RENAMED_AGAIN, 2));
    session.fixture.close().await;
}

/// Wrong behavior rejected: a rename that arrives while the lane waits to retry an earlier one
/// is never read, so Central is given the earlier title and the lane leaves.
#[tokio::test]
async fn a_second_rename_made_while_central_is_away_is_the_one_central_stores() {
    // Arrange
    let mut session = FencedSession::start(
        "router-title-fence-superseded",
        "019f0000-0000-7000-8000-00000000d165",
    )
    .await;
    let run = session.first_run().await;
    session.fixture.take_link_down().await;

    // Act
    session.rename(&run, RENAME_REQUEST, RENAMED).await;
    {
        // A rename its lane never reads is answered only once its call budget passes.
        let second = session.rename(&run, SECOND_RENAME_REQUEST, RENAMED_AGAIN);
        tokio::pin!(second);
        loop {
            tokio::select! {
                biased;
                () = &mut second => break,
                () = scheduler_turns(HELD_TITLE_TURNS) => {
                    session.fixture.clock.advance(PAST_CALL_BUDGET).unwrap();
                }
            }
        }
    }
    session.fixture.bring_link_up().await;
    until_no_title_lane(title_producer(&run.supervisor), &session.target).await;
    let at_central = session.title_at_central().await;
    run.stop().await;

    // Assert: the second title carries the lane's second number.
    assert_eq!(at_central, stored(RENAMED_AGAIN, 2));
    session.fixture.close().await;
}

/// Wrong behavior rejected: the fence lives only in memory, so the first provider title after
/// a Router restart replaces the person's; or it then refuses the person's next rename.
#[tokio::test]
async fn a_provider_title_after_a_restart_sends_nothing_for_a_renamed_session() {
    // Arrange: Central stored the rename, and the Router stopped.
    let session = FencedSession::start(
        "router-title-fence-restart",
        "019f0000-0000-7000-8000-00000000d161",
    )
    .await;
    let first = session.first_run().await;
    session.rename(&first, RENAME_REQUEST, RENAMED).await;
    let before_restart = session.title_at_central().await;
    first.stop().await;
    let restarted = RouterRun::start(
        &session.fixture,
        &session.store,
        &session.log_path,
        &session.directory,
        RESTARTED_RUN,
    )
    .await;

    // Act
    session.provider_names(&restarted, PROVIDER_TITLE).await;
    session
        .provider_names(&restarted, LATER_PROVIDER_TITLE)
        .await;
    let after_provider_titles = session.title_at_central().await;
    session
        .rename(&restarted, SECOND_RENAME_REQUEST, RENAMED_AGAIN)
        .await;
    let after_second_rename = session.title_at_central().await;
    restarted.stop().await;

    // Assert
    assert_eq!(before_restart, stored(RENAMED, 1));
    assert_eq!(after_provider_titles, stored(RENAMED, 1));
    assert_eq!(after_second_rename, stored(RENAMED_AGAIN, 2));
    session.fixture.close().await;
}

/// Wrong behavior rejected: the fence holds back titles of a session nobody renamed.
#[tokio::test]
async fn provider_titles_still_reach_central_for_a_session_nobody_renamed() {
    // Arrange
    let session = FencedSession::start(
        "router-title-fence-unrenamed",
        "019f0000-0000-7000-8000-00000000d162",
    )
    .await;
    let run = session.first_run().await;

    // Act
    session.provider_names(&run, PROVIDER_TITLE).await;
    let first = session.title_at_central().await;
    session.provider_names(&run, LATER_PROVIDER_TITLE).await;
    let second = session.title_at_central().await;
    run.stop().await;

    // Assert
    assert_eq!(first, stored(PROVIDER_TITLE, 1));
    assert_eq!(second, stored(LATER_PROVIDER_TITLE, 2));
    session.fixture.close().await;
}

/// Wrong behavior rejected: a log that cannot answer yet reads as "nobody renamed it", so the
/// provider's title is sent over the person's; or the title held meanwhile is lost for a
/// session nobody renamed.
#[tokio::test]
async fn a_provider_title_waits_while_the_log_cannot_say_who_named_the_session() {
    // Arrange: one session renamed in an earlier run, one never renamed, and a restarted
    // Router whose log has not finished its startup repair.
    let session = FencedSession::start(
        "router-title-fence-repairing",
        "019f0000-0000-7000-8000-00000000d163",
    )
    .await;
    let (unrenamed, unrenamed_id) = session
        .fixture
        .register_session(&session.store, "router-title-fence-unread")
        .await;
    let first = session.first_run().await;
    session.rename(&first, RENAME_REQUEST, RENAMED).await;
    first.stop().await;
    let restarted = RouterRun::start_before_log_repair(
        &session.fixture,
        &session.store,
        &session.log_path,
        &session.directory,
        RESTARTED_RUN,
    )
    .await;
    let producer = title_producer(&restarted.supervisor);

    // Act 1: the harness names both while the log refuses reads.
    for target in [&session.target, &unrenamed] {
        producer
            .observe_provider_title(target, Some(PROVIDER_TITLE))
            .unwrap();
    }
    scheduler_turns(HELD_TITLE_TURNS).await;
    let both_held = producer.has_title_lane(&session.target) && producer.has_title_lane(&unrenamed);
    let renamed_while_held = session.title_at_central().await;
    let unrenamed_while_held = session.fixture.stored_title(&unrenamed_id).await;

    // Act 2: the log finishes its repair and the lanes ask again.
    restarted.writer.run_startup_recovery().await.unwrap();
    session.fixture.clock.advance(PAST_OWNER_RETRY).unwrap();
    until_no_title_lane(producer, &session.target).await;
    until_no_title_lane(producer, &unrenamed).await;
    let renamed_after_repair = session.title_at_central().await;
    let unrenamed_after_repair = session.fixture.stored_title(&unrenamed_id).await;
    restarted.stop().await;

    // Assert
    assert!(both_held, "each title is kept until the log answers");
    assert_eq!(renamed_while_held, stored(RENAMED, 1));
    assert_eq!(unrenamed_while_held, untitled());
    assert_eq!(renamed_after_repair, stored(RENAMED, 1));
    assert_eq!(unrenamed_after_repair, stored(PROVIDER_TITLE, 1));
    session.fixture.close().await;
}

/// Wrong behavior rejected: the lane learns a person named the session and leaves at once,
/// dropping a rename that reached it while it was asking, whose publisher then hears an error.
#[tokio::test]
async fn a_rename_made_while_the_lane_asks_who_named_the_session_is_still_sent() {
    // Arrange: a lane for a provider title, waiting on the answer.
    let session = FencedSession::start(
        "router-title-fence-racing",
        "019f0000-0000-7000-8000-00000000d164",
    )
    .await;
    let renames = Arc::new(HeldOwnerAnswer::default());
    let (supervisor, producer) = session.producer_asking(&renames).await;
    producer
        .observe_provider_title(&session.target, Some(PROVIDER_TITLE))
        .unwrap();
    renames.until_asked(1).await;

    // Act: the rename is offered first, then the answer arrives.
    let (published, ()) = tokio::join!(
        biased;
        producer.publish_router_title(&session.target, RENAMED_AGAIN),
        async { renames.answer(true) },
    );
    until_no_title_lane(&producer, &session.target).await;

    // Assert
    assert_eq!(published, Ok(()));
    assert_eq!(session.title_at_central().await, stored(RENAMED_AGAIN, 1));
    supervisor.shutdown().await.unwrap();
    session.fixture.close().await;
}

/// Wrong behavior rejected: a rename to the words of a provider title Central never answered is
/// taken for a repeat of a title Central has, so the lane leaves without sending it and its
/// publisher hears an error.
#[tokio::test]
async fn a_rename_that_repeats_an_unanswered_provider_title_is_still_sent() {
    // Arrange: Central is away, so the first provider title goes unanswered; a second one is
    // held while the lane asks who named the session, and Central comes back.
    let mut session = FencedSession::start(
        "router-title-fence-repeated",
        "019f0000-0000-7000-8000-00000000d166",
    )
    .await;
    session.fixture.take_link_down().await;
    let renames = Arc::new(HeldOwnerAnswer::default());
    let (supervisor, producer) = session.producer_asking(&renames).await;
    producer
        .observe_provider_title(&session.target, Some(PROVIDER_TITLE))
        .unwrap();
    renames.until_asked(1).await;
    renames.answer(false);
    producer
        .observe_provider_title(&session.target, Some(LATER_PROVIDER_TITLE))
        .unwrap();
    renames.until_asked(2).await;
    session.fixture.bring_link_up().await;
    let before_rename = session.title_at_central().await;

    // Act: the person's rename repeats the first title, then the answer arrives.
    let (published, ()) = tokio::join!(
        biased;
        producer.publish_router_title(&session.target, PROVIDER_TITLE),
        async { renames.answer(true) },
    );

    // Assert: stored by the time its publisher is answered, past the discarded update's number.
    assert_eq!(before_rename, untitled());
    assert_eq!(published, Ok(()));
    assert_eq!(session.title_at_central().await, stored(PROVIDER_TITLE, 2));
    until_no_title_lane(&producer, &session.target).await;
    supervisor.shutdown().await.unwrap();
    session.fixture.close().await;
}

/// Wrong behavior rejected: a damaged title row reads as "nobody renamed it", so the provider's
/// title is sent over the person's; or it stops the lane, which then takes no later title.
#[tokio::test]
async fn a_provider_title_waits_while_the_sessions_title_row_is_damaged() {
    // Arrange: a session renamed in an earlier run, whose title row was then damaged.
    let session = FencedSession::start(
        "router-title-fence-damaged",
        "019f0000-0000-7000-8000-00000000d167",
    )
    .await;
    let first = session.first_run().await;
    session.rename(&first, RENAME_REQUEST, RENAMED).await;
    first.stop().await;
    let undamaged = session.replace_title_event_number("not a number").await;
    let restarted = RouterRun::start(
        &session.fixture,
        &session.store,
        &session.log_path,
        &session.directory,
        RESTARTED_RUN,
    )
    .await;
    let producer = title_producer(&restarted.supervisor);

    // Act 1: the harness names the session while the row cannot be read.
    producer
        .observe_provider_title(&session.target, Some(PROVIDER_TITLE))
        .unwrap();
    scheduler_turns(HELD_TITLE_TURNS).await;
    let held = producer.has_title_lane(&session.target);
    let while_damaged = session.title_at_central().await;

    // Act 2: the row is repaired and the lane asks again; only a lane still running can leave.
    let damaged = session.replace_title_event_number(&undamaged).await;
    session.fixture.clock.advance(PAST_OWNER_RETRY).unwrap();
    until_no_title_lane(producer, &session.target).await;
    let after_repair = session.title_at_central().await;
    restarted.stop().await;

    // Assert
    assert_eq!(damaged, "not a number");
    assert!(held, "the title is kept until the row can be read");
    assert_eq!(while_damaged, stored(RENAMED, 1));
    assert_eq!(after_repair, stored(RENAMED, 1));
    session.fixture.close().await;
}

/// Wrong behavior rejected: the log's title rule and the one Central's wire enforces drift apart,
/// so a rename is accepted that Central can never take, or one it would take is refused.
#[test]
fn the_logs_title_rule_is_centrals() {
    assert_eq!(
        SESSION_TITLE_MAX_BYTES,
        fleet_identity_protocol::SESSION_TITLE_MAX_BYTES
    );
    for (title, taken) in [
        ("a".to_owned(), true),
        ("a".repeat(1_024), true),
        ("é".repeat(512), true),
        ("a".repeat(1_025), false),
        (format!("{}é", "a".repeat(1_023)), false),
        (String::new(), false),
        ("\0".to_owned(), false),
        ("a\0b".to_owned(), false),
    ] {
        let bytes = title.len();
        assert_eq!(
            validate_session_title(&title).is_ok(),
            taken,
            "{bytes} bytes"
        );
        assert_eq!(
            SessionTitle::try_from(title).is_ok(),
            taken,
            "{bytes} bytes"
        );
    }
}

/// Wrong behavior rejected: a rename Central can never take is answered `Renamed`, or replaces
/// the earlier title in the log or at Central; or the longest title Central takes is refused.
#[tokio::test]
async fn a_rename_central_could_never_take_is_refused_and_central_keeps_the_earlier_one() {
    // Arrange
    let session = FencedSession::start(
        "router-title-fence-limit",
        "019f0000-0000-7000-8000-00000000d168",
    )
    .await;
    let run = session.first_run().await;
    let longest = "é".repeat(SESSION_TITLE_MAX_BYTES / 2);
    session.rename(&run, RENAME_REQUEST, &longest).await;
    let at_limit = session.title_at_central().await;

    // Act
    let too_long = run
        .rename(
            &session.fixture,
            SECOND_RENAME_REQUEST,
            &format!("{longest}a"),
        )
        .await;
    let with_nul = run
        .rename(&session.fixture, THIRD_RENAME_REQUEST, "a\0b")
        .await;
    run.service.publish_pending_titles().await;
    let after_refusals = session.title_at_central().await;
    session
        .rename(&run, FOURTH_RENAME_REQUEST, RENAMED_AGAIN)
        .await;
    let after_valid_rename = session.title_at_central().await;
    run.stop().await;

    // Assert
    assert_eq!(at_limit, stored(&longest, 1));
    for refused in [too_long, with_nul] {
        assert!(
            matches!(
                refused,
                CommandEnding::Refused {
                    reason: CommandRefusalCode::ContentUnsupported,
                    ..
                }
            ),
            "{refused:?}"
        );
    }
    assert_eq!(after_refusals, stored(&longest, 1));
    assert_eq!(after_valid_rename, stored(RENAMED_AGAIN, 2));
    session.fixture.close().await;
}

/// Wrong behavior rejected: a stored title Central could never take counts as a person's title or
/// as none, so the provider's title is dropped or sent; or the person's next rename cannot
/// replace it.
#[tokio::test]
async fn a_stored_title_central_could_never_take_holds_provider_titles_until_the_next_rename() {
    // Arrange
    let session = FencedSession::start(
        "router-title-fence-untakeable",
        "019f0000-0000-7000-8000-00000000d169",
    )
    .await;
    let first = session.first_run().await;
    session.rename(&first, RENAME_REQUEST, RENAMED).await;
    first.stop().await;
    let mut central_title = stored(RENAMED, 1);

    for (untakeable, run, request, renamed, number) in [
        (
            "a".repeat(1_025),
            RESTARTED_RUN,
            SECOND_RENAME_REQUEST,
            RENAMED_AGAIN,
            2,
        ),
        (
            "a\0b".to_owned(),
            SECOND_RESTARTED_RUN,
            THIRD_RENAME_REQUEST,
            RENAMED,
            3,
        ),
    ] {
        session.overwrite_stored_title(&untakeable).await;
        let restarted = RouterRun::start(
            &session.fixture,
            &session.store,
            &session.log_path,
            &session.directory,
            run,
        )
        .await;
        let producer = title_producer(&restarted.supervisor);

        // Act 1: the harness names the session while its stored title cannot be read.
        producer
            .observe_provider_title(&session.target, Some(PROVIDER_TITLE))
            .unwrap();
        scheduler_turns(HELD_TITLE_TURNS).await;
        let held = producer.has_title_lane(&session.target);
        let while_untakeable = session.title_at_central().await;

        // Act 2: the person renames it again.
        session.rename(&restarted, request, renamed).await;
        until_no_title_lane(producer, &session.target).await;
        let after_rename = session.title_at_central().await;
        restarted.stop().await;

        // Assert
        assert!(held, "the title is kept until the stored one can be read");
        assert_eq!(while_untakeable, central_title);
        central_title = stored(renamed, number);
        assert_eq!(after_rename, central_title);
    }
    session.fixture.close().await;
}
