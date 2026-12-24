//! One session whose names the title fence decides (`N4`): its Router runs over one session log,
//! that log's title row, and an answer to "did a person name it" that the test holds.

use std::{path::PathBuf, sync::Arc};

use collaboration_protocol::{ProviderIdentity, SessionRef};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_calls::CommandEnding;
use switchboard_session_events::{ProviderSessionEventHub, session_log_input, session_log_key};
use switchboard_session_registration::{
    ManualTitleCheck, ManualTitleOwnership, SessionTitleProducer,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::{Mutex, mpsc, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::CentralSessionId;

use super::router_title_central_fixture::{TitleCentral, title_producer, until_no_title_lane};
use super::router_title_run_fixture::{OneSession, RouterRun};

const FIRST_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0e01";

/// One registered session on a Mac whose Router keeps a session log.
pub(super) struct FencedSession {
    pub(super) fixture: TitleCentral,
    pub(super) store: Arc<Mutex<ProviderOperationStore>>,
    pub(super) target: SessionRef,
    pub(super) central_id: CentralSessionId,
    pub(super) directory: Arc<OneSession>,
    pub(super) log_path: PathBuf,
}

impl FencedSession {
    pub(super) async fn start(name: &str, grant_request: &str) -> Self {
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
    pub(super) async fn first_run(&self) -> RouterRun {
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

    pub(super) async fn rename(&self, run: &RouterRun, request: &str, title: &str) {
        let ending = run.rename(&self.fixture, request, title).await;
        assert!(
            matches!(&ending, CommandEnding::Renamed { title: named, .. } if named == title),
            "{ending:?}"
        );
    }

    /// The harness names the session `title` in `run`; waits until no lane is left to send it.
    pub(super) async fn provider_names(&self, run: &RouterRun, title: &str) {
        let producer = title_producer(&run.supervisor);
        producer
            .observe_provider_title(&self.target, Some(title))
            .unwrap();
        until_no_title_lane(producer, &self.target).await;
    }

    async fn log_connection(&self) -> SqliteConnection {
        let options = SqliteConnectOptions::new().filename(&self.log_path);
        SqliteConnection::connect_with(&options).await.unwrap()
    }

    /// Writes `title` over the log's one stored title, as no rename could.
    pub(super) async fn overwrite_stored_title(&self, title: &str) {
        let mut connection = self.log_connection().await;
        let changed = sqlx::query("UPDATE session_titles SET title = ?")
            .bind(title)
            .execute(&mut connection)
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        connection.close().await.unwrap();
    }

    /// Stores `number` as the event number of the log's one title, whatever it is; returns the
    /// one it replaced.
    pub(super) async fn replace_title_event_number(&self, number: &str) -> String {
        let mut connection = self.log_connection().await;
        let replaced =
            sqlx::query_scalar("SELECT CAST(title_event_number AS TEXT) FROM session_titles")
                .fetch_one(&mut connection)
                .await
                .unwrap();
        let changed = sqlx::query("UPDATE session_titles SET title_event_number = ?")
            .bind(number)
            .execute(&mut connection)
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        connection.close().await.unwrap();
        replaced
    }

    /// The supervisor to shut down at the end, and a title producer whose lanes ask `renames`.
    pub(super) async fn producer_asking(
        &self,
        renames: &Arc<HeldOwnerAnswer>,
    ) -> (Arc<crate::ExternalProviderSupervisor>, SessionTitleProducer) {
        let hub = ProviderSessionEventHub::new(
            self.fixture.clock.clone(),
            crate::provider_test_support::registration_scope(Arc::clone(&self.store)),
        );
        let (supervisor, registrar) = self
            .fixture
            .unstarted_supervisor(Arc::clone(&self.store), hub)
            .await;
        let producer =
            SessionTitleProducer::new(registrar, TaskTracker::new(), CancellationToken::new())
                .with_manual_title_ownership(Arc::clone(renames) as Arc<dyn ManualTitleOwnership>);
        (supervisor, producer)
    }

    pub(super) async fn title_at_central(&self) -> Vec<Vec<central_storage::SqlValue>> {
        self.fixture.stored_title(&self.central_id).await
    }
}

/// Answers whether a person named the session with what the test gives, in order, waiting for it.
pub(super) struct HeldOwnerAnswer {
    asked: watch::Sender<usize>,
    given: mpsc::UnboundedSender<bool>,
    answers: Mutex<mpsc::UnboundedReceiver<bool>>,
}

impl Default for HeldOwnerAnswer {
    fn default() -> Self {
        let (given, answers) = mpsc::unbounded_channel();
        Self {
            asked: watch::Sender::new(0),
            given,
            answers: Mutex::new(answers),
        }
    }
}

impl HeldOwnerAnswer {
    pub(super) async fn until_asked(&self, times: usize) {
        self.asked
            .subscribe()
            .wait_for(|asked| *asked >= times)
            .await
            .unwrap();
    }

    pub(super) fn answer(&self, renamed: bool) {
        self.given.send(renamed).unwrap();
    }
}

impl ManualTitleOwnership for HeldOwnerAnswer {
    fn has_manual_title<'call>(&'call self, _target: &'call SessionRef) -> ManualTitleCheck<'call> {
        Box::pin(async {
            self.asked.send_modify(|asked| *asked += 1);
            Ok(self.answers.lock().await.recv().await.unwrap())
        })
    }
}
