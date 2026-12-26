//! One real session log writer, the read service over it, and the Host-side ports a test
//! programs: which sessions the Router holds and who is a destination of which approval.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_calls::{
    FollowFrame, PageRequest, PageResponse, PageSelector, ReadContractVersion, SessionCallResponse,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogKey, SessionLogSessionInput, SessionLogStore,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, UserBody,
};
use switchboard_session_ports::{
    AdmittedTicketBinding, FollowFrames, SessionReadPort, TicketAuthorityFloors,
    VerifiedReadPrincipal,
    test_support::{
        bound_workspace_ticket_reader, fixture_feed_epoch, local_owner_reader, read_grant,
        workspace_ticket_reader,
    },
};
use switchboard_session_read_service::{
    ApprovalWaitDisclosure, DirectoryLookup, ReadConnection, ReadLimits, ReadServiceParts,
    ReadSessionDirectory, RevocationGate, SessionDirectoryEntry, SessionReadService,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{
    ApprovalRequestId, AttachmentGeneration, CentralSessionId, MachineId, PersonId, RouterRunId,
    SessionId, SessionReadAddress, WorkspaceId,
};

pub const MACHINE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0001";
pub const RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0002";
pub const RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0003";
pub const FLOORS: TicketAuthorityFloors = TicketAuthorityFloors {
    organization_revision: 1,
    person_revision: 1,
};

pub fn person(last: u8) -> PersonId {
    format!("01a22cde-9655-7901-9dfd-3bd58f3b10{last:02x}")
        .parse()
        .expect("person")
}

pub fn workspace(last: u8) -> WorkspaceId {
    format!("01a22cde-9655-7901-9dfd-3bd58f3b20{last:02x}")
        .parse()
        .expect("workspace")
}

/// A person reading through a ticket that grants `workspaces` at epoch and allowance 1.
pub fn ticket_reader(person_id: PersonId, workspaces: &[&WorkspaceId]) -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        person_id,
        FLOORS,
        workspaces
            .iter()
            .map(|workspace| read_grant((*workspace).clone(), 1, 1))
            .collect(),
    )
    .expect("mint")
}

/// As [`ticket_reader`], for a ticket admitted under `binding`: its own key, expiry and feed
/// session.
pub fn bound_ticket_reader(
    person_id: PersonId,
    workspaces: &[&WorkspaceId],
    binding: AdmittedTicketBinding,
) -> VerifiedReadPrincipal {
    bound_workspace_ticket_reader(
        person_id,
        FLOORS,
        binding,
        workspaces
            .iter()
            .map(|workspace| read_grant((*workspace).clone(), 1, 1))
            .collect(),
    )
    .expect("mint")
}

/// A person who may read and drive `workspaces` (D43, M4).
pub fn ticket_driver(person_id: PersonId, workspaces: &[&WorkspaceId]) -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        person_id,
        FLOORS,
        workspaces
            .iter()
            .map(|workspace| {
                switchboard_session_ports::test_support::drive_grant((*workspace).clone(), 1, 1)
            })
            .collect(),
    )
    .expect("mint")
}

pub fn owner() -> VerifiedReadPrincipal {
    local_owner_reader(person(1)).expect("mint")
}

/// The sessions this Router holds, as the Host would report them. Counts every lookup, and has
/// no way to start or load anything.
#[derive(Default)]
pub struct MapDirectory {
    entries: Mutex<BTreeMap<SessionId, SessionDirectoryEntry>>,
    pub signals: std::sync::OnceLock<DirectorySignals>,
}

pub struct DirectorySignals {
    sessions: tokio::sync::watch::Sender<u64>,
    session_row_writes: Arc<AtomicU64>,
    pub credentials: tokio::sync::watch::Sender<u64>,
    pub read_scope: tokio::sync::watch::Sender<u64>,
}

impl Default for DirectorySignals {
    fn default() -> Self {
        Self {
            sessions: tokio::sync::watch::channel(0).0,
            session_row_writes: Arc::default(),
            credentials: tokio::sync::watch::channel(0).0,
            read_scope: tokio::sync::watch::channel(0).0,
        }
    }
}

impl DirectorySignals {
    pub fn notify_session_change(&self) {
        self.sessions.send_modify(|revision| {
            *revision = revision.wrapping_add(1);
            self.session_row_writes.store(*revision, Ordering::Relaxed);
        });
    }

    pub fn session_revision(&self) -> u64 {
        *self.sessions.borrow()
    }
}

impl MapDirectory {
    pub fn put(&self, session_id: SessionId, entry: SessionDirectoryEntry) {
        self.entries
            .lock()
            .expect("directory")
            .insert(session_id, entry);
    }

    pub fn move_attachment(&self, session_id: &SessionId) {
        let mut entries = self.entries.lock().expect("directory");
        let entry = entries.get_mut(session_id).expect("session");
        entry.attachment_generation = entry.attachment_generation.next().expect("next");
    }
}

impl ReadSessionDirectory for MapDirectory {
    fn archived<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> switchboard_session_read_service::DirectoryLookup<
        'a,
        switchboard_session_read_service::SessionDirectoryEntry,
    > {
        Box::pin(async { None })
    }
    fn binding_changes(
        &self,
    ) -> DirectoryLookup<'_, switchboard_session_read_service::BindingChanges> {
        Box::pin(async {
            let signals = self.signals.get()?;
            Some(switchboard_session_read_service::BindingChanges::new(
                signals.sessions.subscribe(),
                signals.credentials.subscribe(),
                signals.read_scope.subscribe(),
                Arc::clone(&signals.session_row_writes),
            ))
        })
    }

    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry> {
        let found = self
            .entries
            .lock()
            .expect("directory")
            .get(session_id)
            .cloned();
        Box::pin(async move { found })
    }

    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        let found = self
            .entries
            .lock()
            .expect("directory")
            .iter()
            .find(|(_, entry)| entry.log_key == *log_key)
            .map(|(session_id, entry)| (session_id.clone(), entry.attachment_generation));
        Box::pin(async move { found })
    }
}

/// Who is a destination of which approval, as custody would say.
#[derive(Default)]
pub struct MapDisclosure {
    destinations: Mutex<BTreeMap<(PersonId, String), ApprovalRequestId>>,
}

impl MapDisclosure {
    pub fn allow(&self, person_id: PersonId, private_ref: &str, request: ApprovalRequestId) {
        self.destinations
            .lock()
            .expect("disclosure")
            .insert((person_id, private_ref.to_owned()), request);
    }
}

impl ApprovalWaitDisclosure for MapDisclosure {
    fn destination_request(
        &self,
        principal: &VerifiedReadPrincipal,
        private_ref: &str,
    ) -> Option<ApprovalRequestId> {
        self.destinations
            .lock()
            .expect("disclosure")
            .get(&(principal.person_id().clone(), private_ref.to_owned()))
            .cloned()
    }
}

/// One session the rig made.
#[derive(Clone, Debug)]
pub struct TestSession {
    pub key: SessionLogKey,
    pub address: SessionReadAddress,
}

pub struct Rig {
    pub writer: Arc<SessionLogWriter>,
    pub clock: Arc<ManualClock>,
    pub gate: Arc<RevocationGate>,
    pub directory: Arc<MapDirectory>,
    pub disclosure: Arc<MapDisclosure>,
    pub service: SessionReadService,
    stop: CancellationToken,
    /// The writer's task; a restart waits for it to end before closing the old log.
    writer_task: Option<tokio::task::JoinHandle<()>>,
    _folder: Arc<tempfile::TempDir>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Rig {
    pub async fn open() -> Self {
        Self::open_with(ReadLimits::default()).await
    }

    pub async fn open_with(limits: ReadLimits) -> Self {
        Self::configured(limits, std::convert::identity).await
    }

    pub async fn configured(
        limits: ReadLimits,
        configure: impl FnOnce(SessionLogStore) -> SessionLogStore,
    ) -> Self {
        let folder = Arc::new(tempfile::tempdir().expect("folder"));
        Self::start(
            folder,
            Arc::new(MapDirectory::default()),
            Arc::new(MapDisclosure::default()),
            limits,
            RUN,
            true,
            configure,
        )
        .await
    }

    async fn start(
        folder: Arc<tempfile::TempDir>,
        directory: Arc<MapDirectory>,
        disclosure: Arc<MapDisclosure>,
        limits: ReadLimits,
        run: &str,
        repaired: bool,
        configure: impl FnOnce(SessionLogStore) -> SessionLogStore,
    ) -> Self {
        let path = folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp_millis(1_796_000_000_000).expect("time"),
        ));
        let store = SessionLogStore::open(&path).await.expect("writer");
        let (writer, task) = SessionLogWriter::with_store(
            configure(store),
            Arc::clone(&clock) as Arc<dyn RuntimeClock>,
            RecordingBudget::default(),
        );
        if repaired {
            writer.run_startup_recovery().await.expect("repair");
        }
        let stop = CancellationToken::new();
        let writer_task = tokio::spawn(task.run(stop.clone()));
        // The Router's ticket authority feed has synced, in the session fixture tickets were
        // admitted under; a case that needs it lost or replaced says so.
        let gate = Arc::new(RevocationGate::new(
            Arc::clone(&clock) as Arc<dyn RuntimeClock>
        ));
        gate.authority_ready(fixture_feed_epoch());
        let service = SessionReadService::new(ReadServiceParts {
            writer: Arc::clone(&writer),
            directory: Arc::clone(&directory) as Arc<dyn ReadSessionDirectory>,
            disclosure: Arc::clone(&disclosure) as Arc<dyn ApprovalWaitDisclosure>,
            gate: Arc::clone(&gate),
            clock: Arc::clone(&clock) as Arc<dyn RuntimeClock>,
            machine_id: MACHINE.parse().expect("machine"),
            router_run_id: run.parse().expect("run"),
            limits,
        });
        Self {
            writer,
            clock,
            gate,
            directory,
            disclosure,
            service,
            stop,
            writer_task: Some(writer_task),
            _folder: folder,
        }
    }

    /// The same log, directory and disclosure after a Router restart: a new run, a new
    /// writer that repairs open work, and a read service with no pins or result sets.
    ///
    /// Match Host shutdown even when a pending join still holds the old writer.
    /// Close its pools and writer before reopening the file for the new run.
    pub async fn restart(mut self, repaired: bool) -> Self {
        self.stop.cancel();
        if let Some(writer_task) = self.writer_task.take() {
            writer_task.await.expect("the old writer task ended");
        }
        let folder = Arc::clone(&self._folder);
        let directory = Arc::clone(&self.directory);
        let disclosure = Arc::clone(&self.disclosure);
        self.writer
            .close_log(&CancellationToken::new())
            .await
            .expect("the old run's log closes");
        drop(self);
        Self::start(
            folder,
            directory,
            disclosure,
            ReadLimits::default(),
            RESTARTED_RUN,
            repaired,
            std::convert::identity,
        )
        .await
    }

    pub fn machine_id(&self) -> MachineId {
        MACHINE.parse().expect("machine")
    }

    pub fn run_id(&self) -> RouterRunId {
        RUN.parse().expect("run")
    }

    /// A session with a log, bound to `workspace` (or local-only), listed in the directory.
    pub async fn add_session(
        &self,
        name: &str,
        workspace: Option<&WorkspaceId>,
        running: bool,
    ) -> TestSession {
        let key = SessionLogKey::new(format!("service/endpoint/{name}"));
        self.writer
            .ensure_session(&SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            })
            .await
            .expect("session");
        if let Some(workspace) = workspace {
            let central: CentralSessionId = self
                .writer
                .mint_event_id()
                .as_str()
                .parse()
                .expect("central id");
            self.writer
                .bind_registration(&key, &central, Some(workspace))
                .await
                .expect("bind");
        }
        let session_id: SessionId = name.parse().expect("session id");
        self.directory.put(
            session_id.clone(),
            SessionDirectoryEntry {
                workspace_id: workspace.cloned(),
                log_key: key.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
                running,
            },
        );
        TestSession {
            key,
            address: SessionReadAddress {
                machine_id: self.machine_id(),
                session_id,
                attachment_generation: AttachmentGeneration::INITIAL,
            },
        }
    }

    /// Saves one event through the writer's forced group and returns its number.
    pub async fn save(&self, session: &TestSession, payload: SessionLogEventPayload) -> u64 {
        self.writer
            .commit_events(
                session.key.clone(),
                None,
                vec![self.writer.new_event(payload)],
            )
            .await
            .expect("saved")
            .durable_end()
            .expect("one event")
    }

    /// Saves events caused by the command `request_id` in one forced group; returns the last
    /// event's number.
    pub async fn save_command(
        &self,
        session: &TestSession,
        request_id: &str,
        payloads: Vec<SessionLogEventPayload>,
    ) -> u64 {
        self.writer
            .commit_events(
                session.key.clone(),
                None,
                payloads
                    .into_iter()
                    .map(|payload| self.writer.new_command_event(request_id, payload))
                    .collect(),
            )
            .await
            .expect("saved")
            .durable_end()
            .expect("events")
    }

    pub fn connect(&self) -> ReadConnection {
        self.service.connect()
    }

    pub(super) fn log_path(&self) -> std::path::PathBuf {
        self._folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME)
    }
}

pub fn reply(id: &str, place: u64, text: &str) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn")),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group"),
                order: ItemOrder::from(place),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

/// The text of a message item.
pub fn text_of(item: &Item) -> &str {
    match &item.body {
        ItemBody::User {
            body: UserBody::Message { text, .. },
        }
        | ItemBody::Assistant {
            body: AssistantBody::Message { text } | AssistantBody::Thinking { text },
            ..
        } => text.text(),
        _ => "",
    }
}

pub fn limit(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).expect("positive")
}

/// A newest page of at most `count` items under a generous byte budget.
pub async fn newest_page(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    count: u32,
) -> PageResponse {
    connection
        .page(
            principal,
            PageRequest {
                address: session.address.clone(),
                selector: PageSelector::Newest,
                limit: limit(count),
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

/// The body of an answered call.
pub fn body_of<Body: std::fmt::Debug>(response: SessionCallResponse<Body>) -> Body {
    match response {
        SessionCallResponse::Ok { body, .. } => body,
        other => panic!("expected an answer, got {other:?}"),
    }
}

/// Every frame up to and including the end frame.
pub async fn drain<Frames: FollowFrames>(frames: &mut Frames) -> Vec<FollowFrame> {
    let mut seen = Vec::new();
    while let Some(frame) = frames.next_frame().await {
        let end = matches!(frame, FollowFrame::End { .. });
        seen.push(frame);
        if end {
            break;
        }
    }
    seen
}

/// The next frame, stepping the injected clock while it waits so coalesced text is sent. No
/// wall clock is read; a frame that never comes fails after a bounded number of steps.
pub async fn next_stepping_clock<Frames: FollowFrames>(
    frames: &mut Frames,
    clock: &ManualClock,
    step: std::time::Duration,
) -> FollowFrame {
    let mut next = std::pin::pin!(frames.next_frame());
    for _ in 0..100_000 {
        tokio::select! {
            biased;
            frame = &mut next => return frame.expect("a frame before the stream ended"),
            () = tokio::task::yield_now() => clock.advance(step).expect("advance"),
        }
    }
    panic!("no frame arrived");
}

/// The next frame if it arrives within `turns` scheduler turns, without moving any clock;
/// `None` when the stream has nothing to say promptly.
pub async fn next_within_turns<Frames: FollowFrames>(
    frames: &mut Frames,
    turns: usize,
) -> Option<FollowFrame> {
    let mut next = std::pin::pin!(frames.next_frame());
    for _ in 0..turns {
        tokio::select! {
            biased;
            frame = &mut next => return frame,
            () = tokio::task::yield_now() => {}
        }
    }
    None
}

/// Saves an item finished at `place` with `text`.
pub fn finished(id: &str, place: u64, text: &str) -> SessionLogEventPayload {
    SessionLogEventPayload::ItemFinished {
        item: reply(id, place, text),
    }
}
