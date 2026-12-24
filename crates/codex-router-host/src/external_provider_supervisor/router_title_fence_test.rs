//! `N4` — a person's rename through the Router is never replaced at Central by a title the
//! session's provider gives: not while the rename is still owed, not once Central stored it,
//! and not after a Router restart on the same session log. The renames go through the real
//! command owner and log; the provider titles go to the producer the Host composed.
//!
//! Waits are bounded by attempts, never by wall-clock time.

use std::{path::PathBuf, sync::Arc, time::Duration};

use collaboration_protocol::{ProviderIdentity, SessionRef};
use switchboard_session_calls::CommandEnding;
use switchboard_session_events::{ProviderSessionEventHub, session_log_input, session_log_key};
use switchboard_session_registration::{
    ManualTitleCheck, ManualTitleOwnership, SessionTitleProducer,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::{Mutex, Semaphore, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::CentralSessionId;

use super::router_title_central_fixture::{
    TitleCentral, scheduler_turns, stored, title_producer, until_no_title_lane, untitled,
};
use super::router_title_run_fixture::{OneSession, RouterRun};

const RENAMED: &str = "Named by a person";
const RENAMED_AGAIN: &str = "Named again by a person";
const PROVIDER_TITLE: &str = "Named by the harness";
const LATER_PROVIDER_TITLE: &str = "Named later by the harness";
const FIRST_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e01";
const RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e02";
const RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e03";
const SECOND_RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e04";
/// Scheduler turns a held title is watched for before it counts as held.
const HELD_TITLE_TURNS: usize = 10_000;
/// More than the longest a lane holds a title before asking again who names the session.
const PAST_OWNER_RETRY: Duration = Duration::from_secs(2);

/// More than the longest a publisher waits for Central to settle its title.
const PAST_CALL_BUDGET: Duration = Duration::from_secs(16);

/// One registered session on a Mac whose Router keeps a session log.
struct FencedSession {
    fixture: TitleCentral,
    store: Arc<Mutex<ProviderOperationStore>>,
    target: SessionRef,
    central_id: CentralSessionId,
    directory: Arc<OneSession>,
    log_path: PathBuf,
}

impl FencedSession {
    async fn start(name: &str, grant_request: &str) -> Self {
        let fixture = TitleCentral::start(name, grant_request).await;
        let store = fixture.open_store().await;
        let (target, central_id) = fixture.register_session(&store, name).await;
        let board = ProviderIdentity::session_to_board(&target).unwrap();
        let directory = Arc::new(OneSession::listing(&session_log_key(&board)));
        let log_path = fixture.root().join("session-log.sqlite");
        Self {
            fixture,
            store,
            target,
            central_id,
            directory,
            log_path,
        }
    }

    /// The Router's first run, whose log knows the session.
    async fn first_run(&self) -> RouterRun {
        let run = RouterRun::start(
            &self.fixture,
            &self.store,
            &self.log_path,
            &self.directory,
            FIRST_RUN,
        )
        .await;
        let board = ProviderIdentity::session_to_board(&self.target).unwrap();
        run.writer
            .ensure_session(&session_log_input(&board))
            .await
            .unwrap();
        run
    }

    async fn rename(&self, run: &RouterRun, request: &str, title: &str) {
        let ending = run.rename(&self.fixture, request, title).await;
        assert!(
            matches!(&ending, CommandEnding::Renamed { title: named, .. } if named == title),
            "{ending:?}"
        );
    }

    /// The harness names the session `title` in `run`; waits until no lane is left to send it.
    async fn provider_names(&self, run: &RouterRun, title: &str) {
        let producer = title_producer(&run.supervisor);
        producer
            .observe_provider_title(&self.target, Some(title))
            .unwrap();
        until_no_title_lane(producer, &self.target).await;
    }

    async fn title_at_central(&self) -> Vec<Vec<central_storage::SqlValue>> {
        self.fixture.stored_title(&self.central_id).await
    }
}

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
    let hub =
        ProviderSessionEventHub::new(Arc::clone(&session.store), session.fixture.clock.clone());
    let (supervisor, registrar) = session
        .fixture
        .unstarted_supervisor(Arc::clone(&session.store), hub)
        .await;
    let renames = Arc::new(HeldOwnerAnswer::default());
    let producer =
        SessionTitleProducer::new(registrar, TaskTracker::new(), CancellationToken::new())
            .with_manual_title_ownership(Arc::clone(&renames) as Arc<dyn ManualTitleOwnership>);
    producer
        .observe_provider_title(&session.target, Some(PROVIDER_TITLE))
        .unwrap();
    renames
        .asked
        .subscribe()
        .wait_for(|asked| *asked)
        .await
        .unwrap();

    // Act: the rename is offered first, then the answer arrives.
    let (published, ()) = tokio::join!(
        biased;
        producer.publish_router_title(&session.target, RENAMED_AGAIN),
        async { renames.answer.add_permits(1) },
    );
    until_no_title_lane(&producer, &session.target).await;

    // Assert
    assert_eq!(published, Ok(()));
    assert_eq!(session.title_at_central().await, stored(RENAMED_AGAIN, 1));
    supervisor.shutdown().await.unwrap();
    session.fixture.close().await;
}

/// Answers "a person named it" only once the test lets it.
struct HeldOwnerAnswer {
    asked: watch::Sender<bool>,
    answer: Semaphore,
}

impl Default for HeldOwnerAnswer {
    fn default() -> Self {
        Self {
            asked: watch::Sender::new(false),
            answer: Semaphore::new(0),
        }
    }
}

impl ManualTitleOwnership for HeldOwnerAnswer {
    fn has_manual_title<'call>(&'call self, _target: &'call SessionRef) -> ManualTitleCheck<'call> {
        Box::pin(async {
            self.asked.send_replace(true);
            let _permit = self.answer.acquire().await.unwrap();
            Ok(true)
        })
    }
}
