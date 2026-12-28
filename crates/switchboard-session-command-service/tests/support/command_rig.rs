//! One real session log writer on a SQLite file, the command owner over it, and the ports a
//! test programs: the sessions the Router holds, the made-up agent and Central's stand-in.
//! Time is one injected manual clock; a restart ends the old run as a stopped process's ends.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use router_clock::{ManualClock, RuntimeClock};
use sqlx::Connection as _;
use switchboard_session_calls::{
    CommandAction, CommandEnding, CommandRequest, CommandResponse, ExpectedIdleState, PromptPart,
    PromptSettings, ReadContractVersion, RequestStatusOutcome, RequestStatusRequest,
    RequestStatusResponse,
};
use switchboard_session_command_service::{
    CommandLimits, CommandServiceParts, CommandStepProbe, NoCommandSteps, SessionCommandService,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter, SessionLogWriterTask};
use switchboard_session_log::{
    CommandEvent, SessionLogEventPayload, SessionLogKey, SessionLogSessionInput, SessionLogStore,
    WaitingEntry,
};
use switchboard_session_payloads::TurnId;
use switchboard_session_ports::{
    SessionCommandPort, TicketAuthorityFloors, VerifiedReadPrincipal,
    test_support::{
        bound_workspace_ticket_reader, drive_grant, drive_only_grant, fixture_feed_epoch,
        fixture_ticket_binding, local_owner_reader, read_grant, workspace_ticket_reader,
    },
};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{
    AttachmentGeneration, CentralSessionId, MachineId, PersonId, RequestId, RouterRunId, SessionId,
    SessionReadAddress, WorkspaceId,
};

use super::made_up_agent::{MadeUpAgent, StandInCentral};

pub const MACHINE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0001";
pub const RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0002";
pub const RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0003";
/// The UTC milliseconds every rig's clock starts at.
pub const START_MS: i64 = 1_796_000_000_000;
/// How long a request stays admissible.
pub const REQUEST_LIFETIME_MS: u64 = 3_600_000;
const FLOORS: TicketAuthorityFloors = TicketAuthorityFloors {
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

/// A request id the sender made (UUIDv7).
pub fn request_id(number: u64) -> RequestId {
    format!("01a22cde-9655-7901-9dfd-{:012x}", 0x5000_0000_u64 + number)
        .parse()
        .expect("request id")
}

/// A person who may read and drive `workspace` (D43).
pub fn driver(person_id: PersonId, workspace_id: &WorkspaceId) -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        person_id,
        FLOORS,
        vec![drive_grant(workspace_id.clone(), 1, 1)],
    )
    .expect("driver")
}

/// [`driver`] with a ticket from another feed session, as after a reconnect to Central.
pub fn driver_in(
    feed_epoch: workspace_ids::TicketAuthoritySyncId,
    person_id: PersonId,
    workspace_id: &WorkspaceId,
) -> VerifiedReadPrincipal {
    let binding = switchboard_session_ports::AdmittedTicketBinding {
        feed_epoch,
        ..fixture_ticket_binding()
    };
    bound_workspace_ticket_reader(
        person_id,
        FLOORS,
        binding,
        vec![drive_grant(workspace_id.clone(), 1, 1)],
    )
    .expect("driver after a reconnect")
}

/// A person who may read `workspace` and not drive it.
pub fn reader(person_id: PersonId, workspace_id: &WorkspaceId) -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        person_id,
        FLOORS,
        vec![read_grant(workspace_id.clone(), 1, 1)],
    )
    .expect("reader")
}

/// A person who may drive `workspace` and not read it (R76).
pub fn drive_only(person_id: PersonId, workspace_id: &WorkspaceId) -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        person_id,
        FLOORS,
        vec![drive_only_grant(workspace_id.clone(), 1, 1)],
    )
    .expect("drive only")
}

/// The local owner of this Mac, without a ticket.
pub fn local_owner(person_id: PersonId) -> VerifiedReadPrincipal {
    local_owner_reader(person_id).expect("owner")
}

/// The sessions this Router holds, as the Host would report them.
#[derive(Default)]
pub struct MapDirectory {
    entries: Mutex<BTreeMap<SessionId, SessionDirectoryEntry>>,
}

impl MapDirectory {
    pub fn put(&self, session_id: SessionId, entry: SessionDirectoryEntry) {
        self.entries
            .lock()
            .expect("directory")
            .insert(session_id, entry);
    }
}

impl ReadSessionDirectory for MapDirectory {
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

/// One session the rig holds.
#[derive(Clone, Debug)]
pub struct TestSession {
    pub key: SessionLogKey,
    pub address: SessionReadAddress,
}

pub fn session_key(name: &str) -> SessionLogKey {
    SessionLogKey::new(format!("service/endpoint/{name}"))
}

pub struct Rig {
    pub writer: Arc<SessionLogWriter>,
    pub clock: Arc<ManualClock>,
    pub gate: Arc<RevocationGate>,
    pub feed: Arc<switchboard_ticket_authority::TicketAuthorityGate>,
    pub directory: Arc<MapDirectory>,
    pub agent: Arc<MadeUpAgent>,
    pub central: Arc<StandInCentral>,
    pub service: SessionCommandService,
    pub path: PathBuf,
    limits: CommandLimits,
    steps: Arc<dyn CommandStepProbe>,
    next_request: Arc<AtomicU64>,
    stop: CancellationToken,
    writer_task: Option<tokio::task::JoinHandle<()>>,
    folder: Arc<tempfile::TempDir>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// What a rig is made of, other than its log and its run.
struct Parts {
    folder: Arc<tempfile::TempDir>,
    clock: Arc<ManualClock>,
    directory: Arc<MapDirectory>,
    agent: Arc<MadeUpAgent>,
    central: Arc<StandInCentral>,
    limits: CommandLimits,
    steps: Arc<dyn CommandStepProbe>,
    next_request: Arc<AtomicU64>,
}

impl Rig {
    pub async fn open() -> Self {
        Self::open_with(CommandLimits::default()).await
    }

    /// A rig whose command owner tells `steps` each step it reaches, so a test can act at an
    /// exact point inside a command.
    pub async fn open_with_steps(steps: Arc<dyn CommandStepProbe>) -> Self {
        let mut parts = Parts::fresh(
            Arc::new(tempfile::tempdir().expect("folder")),
            CommandLimits::default(),
        );
        parts.steps = steps;
        let (writer, task) = parts.open_writer().await;
        Self::start(parts, writer, task, RUN).await
    }

    pub async fn open_with(limits: CommandLimits) -> Self {
        let parts = Parts::fresh(Arc::new(tempfile::tempdir().expect("folder")), limits);
        let (writer, task) = parts.open_writer().await;
        Self::start(parts, writer, task, RUN).await
    }

    /// A rig over a log another process left in `folder`, with `agent` behind its port.
    pub async fn open_existing(folder: Arc<tempfile::TempDir>, agent: MadeUpAgent) -> Self {
        let mut parts = Parts::fresh(folder, CommandLimits::default());
        parts.agent = Arc::new(agent);
        let (writer, task) = parts.open_writer().await;
        Self::start(parts, writer, task, RESTARTED_RUN).await
    }

    /// A rig over a store the test prepared, such as one capped full (V25's cap).
    pub async fn open_on_store(
        folder: Arc<tempfile::TempDir>,
        store: switchboard_session_log::SessionLogStore,
    ) -> Self {
        let parts = Parts::fresh(folder, CommandLimits::default());
        let (writer, task) = SessionLogWriter::with_store(
            store,
            Arc::clone(&parts.clock) as Arc<dyn RuntimeClock>,
            RecordingBudget::default(),
        );
        Self::start(parts, writer, task, RUN).await
    }

    async fn start(
        parts: Parts,
        writer: Arc<SessionLogWriter>,
        task: SessionLogWriterTask,
        run: &str,
    ) -> Self {
        writer.run_startup_recovery().await.expect("repair");
        let stop = CancellationToken::new();
        let writer_task = tokio::spawn(task.run(stop.clone()));
        let gate = Arc::new(RevocationGate::new(
            Arc::clone(&parts.clock) as Arc<dyn RuntimeClock>
        ));
        let feed = Arc::new(switchboard_ticket_authority::TicketAuthorityGate::new(
            gate.clone(),
            parts.clock.clone(),
        ));
        super::authority_feed::sync(&feed, super::authority_feed::snapshot(fixture_feed_epoch()));
        let run_id: RouterRunId = run.parse().expect("run");
        let service = SessionCommandService::new(CommandServiceParts {
            writer: Arc::clone(&writer),
            directory: Arc::clone(&parts.directory) as Arc<dyn ReadSessionDirectory>,
            gate: Arc::clone(&gate),
            agent: Arc::clone(&parts.agent) as _,
            central: Arc::clone(&parts.central) as _,
            clock: Arc::clone(&parts.clock) as Arc<dyn RuntimeClock>,
            machine_id: MACHINE.parse().expect("machine"),
            router_run_id: run_id,
            limits: parts.limits,
            steps: Arc::clone(&parts.steps),
        });
        Self {
            writer,
            clock: parts.clock,
            gate,
            feed,
            directory: parts.directory,
            agent: parts.agent,
            central: parts.central,
            service,
            path: parts.folder.path().join("session-log.sqlite"),
            limits: parts.limits,
            steps: parts.steps,
            next_request: parts.next_request,
            stop,
            writer_task: Some(writer_task),
            folder: parts.folder,
        }
    }

    /// The same log, directory, agent and Central after a Router restart: the old run ends
    /// first, its log is closed, and a new writer repairs open work before anything is served.
    pub async fn restart(mut self) -> Self {
        self.stop.cancel();
        if let Some(writer_task) = self.writer_task.take() {
            writer_task.await.expect("the old writer task ended");
        }
        let parts = Parts {
            folder: Arc::clone(&self.folder),
            clock: Arc::clone(&self.clock),
            directory: Arc::clone(&self.directory),
            agent: Arc::clone(&self.agent),
            central: Arc::clone(&self.central),
            limits: self.limits,
            steps: Arc::clone(&self.steps),
            next_request: Arc::clone(&self.next_request),
        };
        let old_writer = Arc::clone(&self.writer);
        drop(self);
        old_writer
            .close_when_last()
            .await
            .expect("the old run's log closes");
        let (writer, task) = parts.open_writer().await;
        Self::start(parts, writer, task, RESTARTED_RUN).await
    }

    /// Ends this run as a stopped Router's ends and waits until its log file is released, so
    /// another process may open the file next.
    pub async fn close(mut self) {
        self.stop.cancel();
        if let Some(writer_task) = self.writer_task.take() {
            writer_task.await.expect("the writer task ended");
        }
        let writer = Arc::clone(&self.writer);
        drop(self);
        writer
            .close_when_last()
            .await
            .expect("the run's log closes");
    }

    pub fn folder(&self) -> Arc<tempfile::TempDir> {
        Arc::clone(&self.folder)
    }

    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.utc_now().timestamp_millis()).expect("after 1970")
    }

    /// A fresh request id from this rig's sender side.
    pub fn new_request_id(&self) -> RequestId {
        request_id(self.next_request.fetch_add(1, Ordering::SeqCst))
    }

    /// A session with a log, bound to `workspace` (or local-only), listed in the directory.
    pub async fn add_session(&self, name: &str, workspace: Option<&WorkspaceId>) -> TestSession {
        let key = session_key(name);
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
        self.list_session(name, workspace.cloned())
    }

    /// Lists a session whose log already exists, as the Host does after a restart.
    pub async fn adopt_session(&self, name: &str) -> TestSession {
        let head = self
            .writer
            .head(&session_key(name))
            .await
            .expect("read saved header")
            .expect("existing session");
        self.list_session(name, head.workspace_id)
    }

    fn list_session(&self, name: &str, workspace_id: Option<WorkspaceId>) -> TestSession {
        let key = session_key(name);
        let session_id: SessionId = name.parse().expect("session id");
        self.directory.put(
            session_id.clone(),
            SessionDirectoryEntry {
                workspace_id,
                log_key: key.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
                running: true,
            },
        );
        TestSession {
            key,
            address: SessionReadAddress {
                machine_id: MACHINE.parse::<MachineId>().expect("machine"),
                session_id,
                attachment_generation: AttachmentGeneration::INITIAL,
            },
        }
    }

    /// A command for `session` under `request_id`, admissible for an hour.
    pub fn command(
        &self,
        session: &TestSession,
        request_id: &RequestId,
        action: CommandAction,
    ) -> CommandRequest {
        CommandRequest {
            address: session.address.clone(),
            read_version: ReadContractVersion::FIRST,
            request_id: request_id.clone(),
            display_alias: Some(format!("row-{request_id}")),
            sender_sequence: None,
            expires_at_ms: self.now_ms() + REQUEST_LIFETIME_MS,
            action,
        }
    }

    pub async fn submit(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandResponse {
        self.service.submit_command(principal, request).await
    }

    /// The ending of a command the owner decided; anything else fails the test.
    pub async fn ending(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandEnding {
        match self.submit(principal, request).await {
            CommandResponse::Answered { ending, .. } => ending,
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    pub async fn status(
        &self,
        principal: &VerifiedReadPrincipal,
        session: &TestSession,
        request_id: &RequestId,
    ) -> RequestStatusResponse {
        self.service
            .query_request_status(
                principal,
                RequestStatusRequest {
                    address: session.address.clone(),
                    read_version: ReadContractVersion::FIRST,
                    request_id: request_id.clone(),
                },
            )
            .await
    }

    /// The status outcome; a refusal fails the test.
    pub async fn outcome(
        &self,
        principal: &VerifiedReadPrincipal,
        session: &TestSession,
        request_id: &RequestId,
    ) -> RequestStatusOutcome {
        match self.status(principal, session, request_id).await {
            RequestStatusResponse::Answered { outcome, .. } => outcome,
            other => panic!("expected a status answer, got {other:?}"),
        }
    }

    pub async fn waiting(&self, session: &TestSession) -> Vec<WaitingEntry> {
        self.writer
            .waiting_prompts(&session.key)
            .await
            .expect("waiting")
            .entries
    }

    pub async fn rebuilt(&self, session: &TestSession) -> Vec<WaitingEntry> {
        self.writer
            .rebuild_waiting_prompts_from_log(&session.key)
            .await
            .expect("rebuilt")
    }

    /// The session's newest saved event number.
    pub async fn newest(&self, session: &TestSession) -> u64 {
        self.writer
            .head(&session.key)
            .await
            .expect("head")
            .expect("session")
            .newest_event_number
    }

    /// The idle state a screen showing the session now would name (R64).
    pub async fn idle_state(&self, session: &TestSession) -> ExpectedIdleState {
        let (head, last_turn) = self
            .writer
            .current_idle_head(&session.key)
            .await
            .expect("idle head")
            .expect("session");
        ExpectedIdleState {
            history_id: head.history_id.as_str().parse().expect("history id"),
            last_event_number: head.newest_event_number,
            last_turn_id: last_turn.map(|turn| turn.as_str().parse().expect("turn id")),
            issued_at_ms: self.now_ms(),
        }
    }

    /// Every row in the log's events table, read through a second connection.
    pub async fn event_rows(&self) -> i64 {
        count_rows(&self.path, "SELECT COUNT(*) FROM session_events").await
    }

    /// The running turn ends at the agent and the hub tells the command owner.
    pub async fn end_turn(&self, session: &TestSession) -> TurnId {
        let turn = self.agent.end_turn().expect("a turn was running");
        self.service.turn_ended(&session.key, &turn).await;
        turn
    }
}

impl Parts {
    fn fresh(folder: Arc<tempfile::TempDir>, limits: CommandLimits) -> Self {
        Self {
            folder,
            clock: Arc::new(ManualClock::new(
                chrono::DateTime::from_timestamp_millis(START_MS).expect("time"),
            )),
            directory: Arc::new(MapDirectory::default()),
            agent: Arc::new(MadeUpAgent::default()),
            central: Arc::new(StandInCentral::default()),
            limits,
            steps: Arc::new(NoCommandSteps),
            next_request: Arc::new(AtomicU64::new(1)),
        }
    }

    async fn open_writer(&self) -> (Arc<SessionLogWriter>, SessionLogWriterTask) {
        SessionLogWriter::open(
            &self.folder.path().join("session-log.sqlite"),
            Arc::clone(&self.clock) as Arc<dyn RuntimeClock>,
            RecordingBudget::default(),
        )
        .await
        .expect("writer")
    }
}

/// One count from the log file, read through a connection of its own.
pub async fn count_rows(path: &std::path::Path, query: &str) -> i64 {
    let mut connection = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("second connection");
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(query.to_owned()))
        .fetch_one(&mut connection)
        .await
        .expect("count");
    connection.close().await.expect("close");
    count
}

/// Every command event the log file holds for session `name`, in order, decoded through a
/// store of its own that runs no repair, so a killed run's file is read as it was left.
pub async fn saved_commands(path: &std::path::Path, name: &str) -> Vec<CommandEvent> {
    let mut store = SessionLogStore::open(path).await.expect("store");
    let head = store
        .head(&session_key(name))
        .await
        .expect("head")
        .expect("session");
    let mut commands = Vec::new();
    let mut after = 0;
    loop {
        let page = store
            .events_after(&head.history_id, after, 512)
            .await
            .expect("events");
        let Some(last) = page.last() else { break };
        after = last.event_number;
        commands.extend(
            page.into_iter()
                .filter_map(|event| match event.record.payload {
                    SessionLogEventPayload::Command { command } => Some(command),
                    _ => None,
                }),
        );
    }
    store.close().await.expect("the store closes");
    commands
}

/// How many events the log file holds under `request_id`, read through a connection of its own.
pub async fn count_events_of_request(path: &std::path::Path, request_id: &RequestId) -> i64 {
    count_rows(
        path,
        &format!(
            "SELECT COUNT(*) FROM session_events WHERE request_id = '{}'",
            request_id.as_str()
        ),
    )
    .await
}

/// Text parts of a prompt.
pub fn text(words: &str) -> Vec<PromptPart> {
    vec![PromptPart::Text {
        text: words.to_owned(),
    }]
}

pub fn auto(words: &str) -> CommandAction {
    CommandAction::AutoPrompt {
        parts: text(words),
        settings: PromptSettings::unchanged(),
    }
}

pub fn queue(words: &str) -> CommandAction {
    CommandAction::QueuePrompt {
        parts: text(words),
        settings: PromptSettings::unchanged(),
    }
}

pub fn steer(words: &str, target: &TurnId) -> CommandAction {
    CommandAction::ExplicitSteer {
        parts: text(words),
        target_turn_id: target.clone(),
    }
}

pub fn start(words: &str, expected: ExpectedIdleState) -> CommandAction {
    CommandAction::ExplicitStart {
        parts: text(words),
        settings: PromptSettings::unchanged(),
        expected_idle_state: expected,
    }
}

pub fn interrupt(target: &TurnId) -> CommandAction {
    CommandAction::InterruptTurn {
        target_turn_id: target.clone(),
    }
}

pub fn version(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).expect("positive")
}

pub fn turn(name: &str) -> TurnId {
    name.parse().expect("turn id")
}

/// The parts a pull-back of a prompt of `words`, sent inline, returns to the composer (R67).
pub fn pulled_back_text(words: &str) -> Vec<switchboard_session_calls::PulledBackPart> {
    vec![switchboard_session_calls::PulledBackPart::Text {
        text: words.to_owned(),
    }]
}
