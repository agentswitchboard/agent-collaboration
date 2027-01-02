//! One Router run for the Router-title tests: the command owner over the Host's real Central
//! port, a session log on a SQLite file that a later run can reopen, and the supervisor with
//! its title producer over `TitleCentral`.

use router_clock::ClockNow as _;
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
use switchboard_session_events::{ProviderSessionEventHub, RecordingBudget, SessionLogWriter};
use switchboard_session_log::SessionLogKey;
use switchboard_session_ports::{
    SessionCommandPort,
    test_support::{fixture_feed_epoch, local_owner_reader},
};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
};
use switchboard_session_store::{ProviderOperationStore, SharedSessionStore};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{AttachmentGeneration, SessionId, SessionReadAddress};

use super::router_title_central_fixture::TitleCentral;
use crate::session_command_adapter::HostSessionCommandAdapter;
use crate::{ExternalProviderSupervisor, LiveSessionOwnership, LiveSessionOwnershipCheck};

const COMMAND_MACHINE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d01";
const READ_SESSION: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d04";
const OWNER_PERSON: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d05";
/// How long a rename stays admissible, on the one clock.
const REQUEST_LIFETIME_MS: u64 = 3_600_000;

/// The titles the log still owes Central for `key`.
pub(super) async fn owed(writer: &SessionLogWriter, key: &SessionLogKey) -> Vec<String> {
    writer
        .unpublished_titles()
        .await
        .unwrap()
        .titles
        .into_iter()
        .filter(|title| title.session_key == *key)
        .map(|title| title.title)
        .collect()
}

/// One Router run: its session log writer over the file, its supervisor with the title
/// producer, and the command owner over the Host adapter.
pub(super) struct RouterRun {
    pub(super) supervisor: Arc<ExternalProviderSupervisor>,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) service: SessionCommandService,
    writer_stop: CancellationToken,
    writer_task: tokio::task::JoinHandle<()>,
}

impl RouterRun {
    /// Starts a run whose log has finished its startup repair.
    pub(super) async fn start(
        fixture: &TitleCentral,
        store: &Arc<Mutex<ProviderOperationStore>>,
        log_path: &Path,
        directory: &Arc<OneSession>,
        run: &str,
    ) -> Self {
        let run = Self::start_before_log_repair(fixture, store, log_path, directory, run).await;
        run.writer.run_startup_recovery().await.unwrap();
        run
    }

    /// Starts a run whose log refuses every read until `run_startup_recovery` runs.
    pub(super) async fn start_before_log_repair(
        fixture: &TitleCentral,
        store: &Arc<Mutex<ProviderOperationStore>>,
        log_path: &Path,
        directory: &Arc<OneSession>,
        run: &str,
    ) -> Self {
        let clock: Arc<dyn RuntimeClock> = fixture.clock.clone();
        let (writer, task) =
            SessionLogWriter::open(log_path, Arc::clone(&clock), RecordingBudget::default())
                .await
                .unwrap();
        let supervisor = fixture
            .supervisor_with_session_log(Arc::clone(store), Arc::clone(&writer))
            .await;
        let writer_stop = CancellationToken::new();
        let writer_task = tokio::spawn(task.run(writer_stop.clone()));
        let shared = Arc::new(SharedSessionStore::new(Arc::clone(store)));
        let hub = Arc::new(ProviderSessionEventHub::new(
            Arc::clone(&clock),
            crate::provider_test_support::registration_scope(Arc::clone(store)),
        ));
        let adapter = Arc::new(HostSessionCommandAdapter {
            owner_person: None,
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

    /// The Mac's local owner renames the session to `title`, as request `request_id`.
    pub(super) async fn rename(
        &self,
        fixture: &TitleCentral,
        request_id: &str,
        title: &str,
    ) -> CommandEnding {
        let now_ms = u64::try_from(fixture.clock.utc_now().timestamp_millis()).unwrap();
        let request = CommandRequest {
            side_lease_id: None,
            address: SessionReadAddress {
                machine_id: COMMAND_MACHINE.parse().unwrap(),
                session_id: READ_SESSION.parse().unwrap(),
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            read_version: ReadContractVersion::SERVED,
            request_id: request_id.parse().unwrap(),
            display_alias: None,
            sender_sequence: None,
            expires_at_ms: now_ms + REQUEST_LIFETIME_MS,
            action: CommandAction::RenameSession {
                title: title.to_owned(),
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
    pub(super) async fn stop(self) {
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
pub(super) struct OneSession {
    entries: StdMutex<BTreeMap<SessionId, SessionDirectoryEntry>>,
}

impl OneSession {
    pub(super) fn listing(key: &SessionLogKey) -> Self {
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
    fn archived<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> switchboard_session_read_service::DirectoryLookup<
        'a,
        switchboard_session_read_service::SessionDirectoryEntry,
    > {
        Box::pin(async { None })
    }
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
