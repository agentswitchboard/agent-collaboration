//! `session-stream/DEL-15` R75 end to end: the command owner over the Host's real Central port
//! (`HostSessionCommandAdapter` over the supervisor's title producer), a real session log on a
//! SQLite file, and a real Tokio Central. A rename whose title Central never settled stays owed
//! in the log across a Router restart, and once Central is back the owner's retry delivers
//! exactly that title and stops owing it.
//!
//! Waits are bounded by attempts, never by wall-clock time.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};

use collaboration_contracts::DeliveryFuture;
use collaboration_protocol::{ProviderIdentity, SessionRef};
use router_clock::RuntimeClock;
use switchboard_session_calls::{
    CommandAction, CommandEnding, CommandRequest, CommandResponse, ReadContractVersion,
};
use switchboard_session_command_service::{
    CommandLimits, CommandServiceParts, NoCommandSteps, SessionCommandService, turn_end_channel,
};
use switchboard_session_events::{
    ProviderSessionEventHub, RecordingBudget, SessionLogWriter, session_log_input, session_log_key,
};
use switchboard_session_log::SessionLogKey;
use switchboard_session_ports::{
    SessionCommandPort,
    test_support::{fixture_feed_epoch, local_owner_reader},
};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{AttachmentGeneration, SessionId, SessionReadAddress};

use super::router_title_central_fixture::{TitleCentral, stored, untitled};
use crate::session_command_adapter::HostSessionCommandAdapter;
use crate::{ExternalProviderSupervisor, LiveSessionOwnership, LiveSessionOwnershipCheck};

const TITLE: &str = "Release notes for 0.2";
const COMMAND_MACHINE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d01";
const FIRST_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d02";
const RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d03";
const READ_SESSION: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d04";
const OWNER_PERSON: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d05";
const RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d06";
/// How long the rename stays admissible, on the one clock.
const REQUEST_LIFETIME_MS: u64 = 3_600_000;

/// Oracle: R75, M21 — the command owner marks a title published only when Central settled
/// it. With Central's link down the rename is answered `Renamed` but its title stays owed;
/// the Router stops (the producer and its lane end) and restarts on the same log, which still
/// owes the title; Central still has none when its link is back; the restarted owner's retry
/// delivers exactly that title, and the log stops owing it.
#[tokio::test]
async fn a_rename_central_never_settled_stays_owed_across_a_restart_until_central_stores_it() {
    // Arrange: a session registered with Central, its log, and the first Router run.
    let mut fixture = TitleCentral::start(
        "router-title-durable",
        "019f0000-0000-7000-8000-00000000d153",
    )
    .await;
    let store = fixture.open_store().await;
    let (target, central_id) = fixture.register_session(&store, "router-renamed").await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let key = session_log_key(&board);
    let log_path = fixture.root().join("session-log.sqlite");
    let directory = Arc::new(OneSession::listing(&key));
    let first = RouterRun::start(&fixture, &store, &log_path, &directory, FIRST_RUN).await;
    first
        .writer
        .ensure_session(&session_log_input(&board))
        .await
        .unwrap();

    // Act 1: Central's link is down while the owner renames the session.
    fixture.take_link_down().await;
    let renamed = first.rename(&fixture).await;
    let owed_before_restart = owed(&first.writer, &key).await;
    let central_before_restart = fixture.stored_title(&central_id).await;

    // Act 2: the Router stops and starts again on the same log; Central comes back.
    first.stop().await;
    let restarted = RouterRun::start(&fixture, &store, &log_path, &directory, RESTARTED_RUN).await;
    let owed_after_restart = owed(&restarted.writer, &key).await;
    fixture.bring_link_up().await;
    let central_before_retry = fixture.stored_title(&central_id).await;
    restarted.service.publish_pending_titles().await;
    let central_after_retry = fixture.stored_title(&central_id).await;
    let owed_after_retry = owed(&restarted.writer, &key).await;
    restarted.stop().await;

    // Assert
    assert!(
        matches!(&renamed, CommandEnding::Renamed { title, .. } if title == TITLE),
        "{renamed:?}"
    );
    assert_eq!(
        owed_before_restart,
        vec![TITLE.to_owned()],
        "the unsettled title stays owed"
    );
    assert_eq!(central_before_restart, untitled());
    assert_eq!(
        owed_after_restart,
        vec![TITLE.to_owned()],
        "the owed title survives the restart"
    );
    assert_eq!(
        central_before_retry,
        untitled(),
        "nothing in memory survived to deliver it"
    );
    assert_eq!(central_after_retry, stored(TITLE, 1));
    assert!(owed_after_retry.is_empty(), "{owed_after_retry:?}");

    fixture.close().await;
}

/// The titles the log still owes Central for `key`.
async fn owed(writer: &SessionLogWriter, key: &SessionLogKey) -> Vec<String> {
    writer
        .unpublished_titles()
        .await
        .unwrap()
        .into_iter()
        .filter(|title| title.session_key == *key)
        .map(|title| title.title)
        .collect()
}

/// One Router run: its session log writer over the file, its supervisor with the title
/// producer, and the command owner over the Host adapter.
struct RouterRun {
    supervisor: Arc<ExternalProviderSupervisor>,
    writer: Arc<SessionLogWriter>,
    service: SessionCommandService,
    writer_stop: CancellationToken,
    writer_task: tokio::task::JoinHandle<()>,
}

impl RouterRun {
    async fn start(
        fixture: &TitleCentral,
        store: &Arc<Mutex<ProviderOperationStore>>,
        log_path: &Path,
        directory: &Arc<OneSession>,
        run: &str,
    ) -> Self {
        let clock: Arc<dyn RuntimeClock> = fixture.clock.clone();
        let supervisor = fixture.supervisor(Arc::clone(store)).await;
        let (writer, task) =
            SessionLogWriter::open(log_path, Arc::clone(&clock), RecordingBudget::default())
                .await
                .unwrap();
        writer.run_startup_recovery().await.unwrap();
        let writer_stop = CancellationToken::new();
        let writer_task = tokio::spawn(task.run(writer_stop.clone()));
        let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(
            store.clone(),
        ));
        let hub = Arc::new(ProviderSessionEventHub::new(
            clock.clone(),
            Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                shared.clone(),
            )),
        ));
        let adapter = Arc::new(HostSessionCommandAdapter {
            supervisor: Arc::clone(&supervisor),
            hub: Arc::new(collaboration_service::JoinedSessionEventHub::new(
                hub,
                shared.clone(),
            )),
            store: shared,
            restore_store: Arc::clone(store),
            ownership: Arc::new(NoLiveOwner),
            local_owner: ProviderIdentity::try_human("title-fixture-owner".to_owned()).unwrap(),
            turn_ends: turn_end_channel().0,
        });
        let gate = Arc::new(RevocationGate::new(Arc::clone(&clock)));
        gate.authority_ready(fixture_feed_epoch());
        let service = SessionCommandService::new(CommandServiceParts {
            writer: Arc::clone(&writer),
            directory: Arc::clone(directory) as Arc<dyn ReadSessionDirectory>,
            gate,
            agent: Arc::clone(&adapter) as _,
            central: adapter as _,
            clock,
            machine_id: COMMAND_MACHINE.parse().unwrap(),
            router_run_id: run.parse().unwrap(),
            limits: CommandLimits::default(),
            steps: Arc::new(NoCommandSteps),
        });
        Self {
            supervisor,
            writer,
            service,
            writer_stop,
            writer_task,
        }
    }

    /// The Mac's local owner renames the session to [`TITLE`].
    async fn rename(&self, fixture: &TitleCentral) -> CommandEnding {
        let now_ms = u64::try_from(fixture.clock.utc_now().timestamp_millis()).unwrap();
        let request = CommandRequest {
            address: SessionReadAddress {
                machine_id: COMMAND_MACHINE.parse().unwrap(),
                session_id: READ_SESSION.parse().unwrap(),
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            read_version: ReadContractVersion::FIRST,
            request_id: RENAME_REQUEST.parse().unwrap(),
            display_alias: None,
            sender_sequence: None,
            expires_at_ms: now_ms + REQUEST_LIFETIME_MS,
            action: CommandAction::RenameSession {
                title: TITLE.to_owned(),
            },
        };
        let owner = local_owner_reader(OWNER_PERSON.parse().unwrap()).unwrap();
        match self.service.submit_command(&owner, request).await {
            CommandResponse::Answered { ending, .. } => ending,
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    /// The Router stops: the command owner and its adapter go, the supervisor stops its title
    /// producer and lanes, and the log's writer ends and closes the file.
    async fn stop(self) {
        let Self {
            supervisor,
            writer,
            service,
            writer_stop,
            writer_task,
        } = self;
        drop(service);
        supervisor.shutdown().await.unwrap();
        drop(supervisor);
        writer_stop.cancel();
        writer_task.await.unwrap();
        writer.close_when_last().await.unwrap();
    }
}

/// The Router's one session, as the Host's read directory lists it.
struct OneSession {
    entries: StdMutex<BTreeMap<SessionId, SessionDirectoryEntry>>,
}

impl OneSession {
    fn listing(key: &SessionLogKey) -> Self {
        Self {
            entries: StdMutex::new(BTreeMap::from([(
                READ_SESSION.parse().unwrap(),
                SessionDirectoryEntry {
                    workspace_id: None,
                    log_key: key.clone(),
                    attachment_generation: AttachmentGeneration::INITIAL,
                    running: true,
                },
            )])),
        }
    }
}

impl ReadSessionDirectory for OneSession {
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry> {
        let found = self.entries.lock().unwrap().get(session_id).cloned();
        Box::pin(async move { found })
    }

    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        let found = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|(_, entry)| entry.log_key == *log_key)
            .map(|(session_id, entry)| (session_id.clone(), entry.attachment_generation));
        Box::pin(async move { found })
    }
}

/// No other client holds the session live.
struct NoLiveOwner;

impl LiveSessionOwnershipCheck for NoLiveOwner {
    fn check<'a>(&'a self, _target: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}
