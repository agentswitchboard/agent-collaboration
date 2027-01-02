//! The production command owner (`compose_session_commands`) over the real Host adapter, a
//! real `ExternalProviderSupervisor` whose hub writes the one session log, and one scripted ACP
//! fixture agent that records every frame it reads. One `ManualClock` is the only time; every
//! wait yields to the runtime and the runner bounds the case.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A rig that cannot start or read its own stores must fail its test."
)]

use router_clock::ClockNow as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codex_router_host::provider_test_support::{
    CommandInputs, CommandProviders, SessionCommandRuntime, compose_session_commands,
};
use codex_router_host::{
    ExternalProviderLaunch, ExternalProviderRuntime, ExternalProviderSupervisor,
    ProviderAcpDeliveryRoute,
};
use collaboration_protocol::{
    ProviderIdentity, ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess,
    SessionId as ProviderSessionId, SessionRef,
};
use provider_session_machines::session_turn_machine::SessionTurn;
use router_clock::{ManualClock, RuntimeClock};
use serde_json::Value;
use switchboard_session_command_service::SessionCommandService;
use switchboard_session_events::{
    ProviderSessionEventHub, SessionLogWriter, session_log_input, session_log_key,
};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, WaitingEntry};
use switchboard_session_payloads::{Item, ItemBody, UserBody};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio_util::sync::CancellationToken;
use workspace_ids::{AttachmentGeneration, RequestId, RouterRunId, SessionId};

use crate::provider_acp_message_fifo_support::{
    NoLivePeer, available_directory, provider_binding, target,
};
use crate::provider_fixture_launch;

use super::agent_output::HeldScript;

pub(super) const MACHINE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0001";
const RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0002";
/// The human the Mac's local owner is to the agent (B2).
const LOCAL_OWNER: &str = "mac-owner";

/// The scripted agent behind the session's endpoint.
#[derive(Clone, Copy, Debug)]
pub(super) enum FixtureAgent {
    /// `provider-steering-agent.ts send-race`: steers by a `_session/steering` call. Its first
    /// prompt's turn runs until `<receipt>.release`; later prompts end at once; a cancel ends
    /// the running turn as cancelled. It never echoes the user message back.
    Steering,
    Cursor,
    /// The same agent with `no-steering`: it advertises no steering.
    NoSteering,
    /// `antigravity-acp-agent.ts reactive`: steers by a concurrent second `session/prompt`, as
    /// `agy acp` does. Its first prompt's turn runs until `<receipt>.release`. It never echoes
    /// the user message back.
    Antigravity,
    /// agy while one of its asks is open: it refuses the steer's prompt, and its held turn ends
    /// on the rig's output signal.
    AskOpen,
    /// Record the competing prompt and both queued prompts across the output barrier.
    HeldQueue,
    /// [`Self::HeldQueue`] that reads a stop of its held turn before the barrier, and then ends
    /// that turn as finished rather than cancelled.
    FinishesDespiteStop,
    /// `scripted-acp-agent.ts` playing one prompt's turn: it holds the turn's output until the
    /// rig signals it over [`Rig::output_signal_path`], then answers and ends the turn. With
    /// `echo_prompt` it first echoes that text back as a `user_message_chunk`, as real agents
    /// do. It records no frames.
    HeldOutput {
        echo_prompt: Option<&'static str>,
    },
}

fn output_signal_path(receipt: &Path) -> PathBuf {
    receipt.with_file_name("output.sock")
}

impl FixtureAgent {
    fn launch(
        self,
        receipt: &Path,
    ) -> (
        ExternalProviderLaunch,
        Arc<dyn acp_client_runtime::ProviderBehavior>,
    ) {
        let receipt = receipt.display().to_string();
        match self {
            Self::Steering | Self::NoSteering | Self::Cursor => {
                let mut arguments = vec!["send-race".to_owned(), receipt];
                if matches!(self, Self::Cursor) {
                    arguments.push("cursor-login".into());
                }
                if matches!(self, Self::NoSteering) {
                    arguments.push("no-steering".to_owned());
                }
                (
                    provider_fixture_launch::launch("provider-steering-agent.ts", arguments),
                    if matches!(self, Self::Cursor) {
                        Arc::new(acp_provider_adapters::CursorAcpBehavior)
                    } else {
                        Arc::new(acp_provider_adapters::StandardAcpBehavior)
                    },
                )
            }
            Self::Antigravity => (
                provider_fixture_launch::launch(
                    "antigravity-acp-agent.ts",
                    vec!["reactive".to_owned(), receipt],
                ),
                Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            ),
            Self::AskOpen => (
                super::agent_output::ask_open_agent(&output_signal_path(Path::new(&receipt))),
                Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            ),
            Self::HeldQueue | Self::FinishesDespiteStop => (
                super::agent_output::held_output_agent(
                    &output_signal_path(Path::new(&receipt)),
                    None,
                    if matches!(self, Self::HeldQueue) {
                        HeldScript::Queue
                    } else {
                        HeldScript::QueueAfterStop
                    },
                ),
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
            ),
            Self::HeldOutput { echo_prompt } => (
                super::agent_output::held_output_agent(
                    &output_signal_path(Path::new(&receipt)),
                    echo_prompt,
                    HeldScript::OnePrompt,
                ),
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
            ),
        }
    }
}

/// The sessions the Router holds, as the Host reports them to the command owner.
#[derive(Default)]
struct MapDirectory {
    entries: Mutex<BTreeMap<SessionId, SessionDirectoryEntry>>,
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

/// One fixture session: the agent's session, its hub name and its log. Its read address is
/// [`session_id`] of its index on [`MACHINE`].
#[derive(Clone, Debug)]
pub(super) struct RigSession {
    pub(super) target: SessionRef,
    pub(super) board: message_board::SessionRef,
    pub(super) key: SessionLogKey,
}

/// The read address's session id of the rig's `index`th session (from 1).
pub(super) fn session_id(index: usize) -> SessionId {
    format!("01a22cde-9655-7901-9dfd-3bd58f3b30{index:02x}")
        .parse()
        .expect("session id")
}

/// What the command owner is composed over, kept so the rig can compose it again.
struct CommandSetup {
    supervisor: Arc<ExternalProviderSupervisor>,
    hub: Arc<ProviderSessionEventHub>,
    route: Arc<ProviderAcpDeliveryRoute>,
    store: Arc<tokio::sync::Mutex<ProviderOperationStore>>,
    writer: Arc<SessionLogWriter>,
    directory: Arc<MapDirectory>,
    gate: Arc<RevocationGate>,
    clock: Arc<dyn RuntimeClock>,
    shutdown: CancellationToken,
}

impl CommandSetup {
    /// The production composition; its tasks run until the rig's shutdown token, a parent of
    /// the runtime's own, or until the runtime is stopped.
    fn compose(&self) -> SessionCommandRuntime {
        compose_session_commands(CommandInputs {
            providers: CommandProviders {
                accounts: None,
                supervisor: Arc::clone(&self.supervisor),
                hub: Arc::clone(&self.hub),
                delivery: Arc::clone(&self.route),
                store: Arc::clone(&self.store),
            },
            writer: Arc::clone(&self.writer),
            directory: Arc::clone(&self.directory) as Arc<dyn ReadSessionDirectory>,
            gate: Arc::clone(&self.gate),
            machine_id: MACHINE.parse().expect("machine"),
            router_run_id: RUN.parse::<RouterRunId>().expect("run"),
            local_owner: human(LOCAL_OWNER),
            clock: Arc::clone(&self.clock),
            shutdown: self.shutdown.clone(),
        })
    }
}

/// The composed command owner over one fixture agent.
pub(super) struct Rig {
    root: tempfile::TempDir,
    receipt: PathBuf,
    pub(super) clock: Arc<ManualClock>,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) hub: Arc<ProviderSessionEventHub>,
    pub(super) supervisor: Arc<ExternalProviderSupervisor>,
    pub(super) service: SessionCommandService,
    commands: Option<SessionCommandRuntime>,
    setup: CommandSetup,
    route: Arc<ProviderAcpDeliveryRoute>,
    sessions: Vec<RigSession>,
    next_request: std::sync::atomic::AtomicU64,
    shutdown: CancellationToken,
}

/// The fixture's `index`th session (from 1), on the fixture endpoint.
fn fixture_session(index: usize) -> SessionRef {
    let mut session = target();
    if index > 1 {
        session.session_id =
            ProviderSessionId::try_from(format!("fixture-session-{index}")).expect("session");
    }
    session
}

fn human(id: &str) -> ProviderIdentity {
    ProviderIdentity::try_human(id.to_owned()).expect("human")
}

impl Rig {
    /// Starts `agent`, opens `sessions` sessions on it, gives each a log, a stored record and
    /// a directory entry, and composes the command owner over them. `ready_gate` makes the
    /// release gate ready as the case's principals need.
    pub(super) async fn start(
        agent: FixtureAgent,
        sessions: usize,
        ready_gate: impl FnOnce(&RevocationGate),
    ) -> Self {
        let clock = crate::provider_test_clock();
        let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
        let root = tempfile::tempdir().expect("rig root");
        let receipt = root.path().join("wire.json");
        let (launch, behavior) = agent.launch(&receipt);
        let runtime = ExternalProviderRuntime::initialize(launch, behavior, runtime_clock.clone())
            .await
            .expect("fixture agent");
        let store = Arc::new(tokio::sync::Mutex::new(
            ProviderOperationStore::open(&root.path().join("operations.sqlite"))
                .await
                .expect("operation store"),
        ));
        let writer = SessionLogWriter::open_running_for_test(
            &root.path().join("session-log.sqlite"),
            runtime_clock.clone(),
        )
        .await
        .expect("session log");
        let hub = Arc::new(
            ProviderSessionEventHub::new(
                runtime_clock.clone(),
                std::sync::Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                    std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                        Arc::clone(&store),
                    )),
                )),
            )
            .with_session_log(Arc::clone(&writer)),
        );
        let binding = provider_binding(&target());
        let supervisor = Arc::new(
            ExternalProviderSupervisor::with_fixture_hub(
                vec![runtime.into_binding(binding.clone())],
                Arc::clone(&store),
                Arc::clone(&hub),
                runtime_clock.clone(),
            )
            .expect("supervisor"),
        );
        let directory = Arc::new(MapDirectory::default());
        let mut opened = Vec::with_capacity(sessions);
        for index in 1..=sessions {
            let session_target = fixture_session(index);
            record_session(&store, &session_target, root.path()).await;
            let created = supervisor
                .open_provider_fixture(&binding.endpoint, root.path().to_owned())
                .await
                .expect("session/new");
            assert_eq!(created, String::from(session_target.session_id.clone()));
            opened.push(log_session(&writer, &directory, session_target, index).await);
        }
        let route = Arc::new(ProviderAcpDeliveryRoute::new(
            target().endpoint.service_id,
            std::iter::once(target().endpoint).collect(),
            available_directory(&target(), &binding),
            Arc::clone(&supervisor),
            Arc::clone(&store),
            Arc::new(NoLivePeer),
            runtime_clock.clone(),
        ));
        let gate = Arc::new(RevocationGate::new(runtime_clock.clone()));
        ready_gate(&gate);
        let shutdown = CancellationToken::new();
        let setup = CommandSetup {
            supervisor: Arc::clone(&supervisor),
            hub: Arc::clone(&hub),
            route: Arc::clone(&route),
            store,
            writer: Arc::clone(&writer),
            directory,
            gate,
            clock: runtime_clock,
            shutdown: shutdown.clone(),
        };
        let commands = setup.compose();
        Self {
            root,
            receipt,
            clock,
            writer,
            hub,
            supervisor,
            service: commands.service().clone(),
            commands: Some(commands),
            setup,
            route,
            sessions: opened,
            next_request: std::sync::atomic::AtomicU64::new(1),
            shutdown,
        }
    }

    /// Stops the command owner and composes a fresh one over the same log, hub, agent,
    /// directory and gate, as a restarted Router composes it: it holds nothing of the earlier
    /// owner in memory, and composing it sends nothing to it or to the agent.
    pub(super) async fn restart_command_owner(&mut self) {
        if let Some(commands) = self.commands.take() {
            commands.stop().await;
        }
        let commands = self.setup.compose();
        self.service = commands.service().clone();
        self.commands = Some(commands);
    }

    /// The `index`th session (from 1).
    pub(super) fn gate(&self) -> &RevocationGate {
        &self.setup.gate
    }

    pub(super) async fn provider_record(&self, session: &RigSession) -> ProviderSessionRecord {
        self.setup
            .store
            .lock()
            .await
            .session_record(&session.target)
            .await
            .expect("read")
            .expect("record")
    }

    pub(super) fn session(&self, index: usize) -> RigSession {
        self.sessions
            .get(index - 1)
            .cloned()
            .expect("the rig opened that session")
    }

    pub(super) fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.utc_now().timestamp_millis()).expect("after 1970")
    }

    /// A fresh request id from the sender (UUIDv7 form).
    pub(super) fn new_request_id(&self) -> RequestId {
        let number = self
            .next_request
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        format!("01a22cde-9655-7901-9dfd-{:012x}", 0x5000_0000_u64 + number)
            .parse()
            .expect("request id")
    }

    /// The finished user messages the log holds for `request_id`, in order.
    pub(super) async fn logged_user_items(
        &self,
        session: &RigSession,
        request_id: &RequestId,
    ) -> Vec<Item> {
        self.writer
            .request_events(&session.key, request_id.as_str())
            .await
            .expect("request events")
            .into_iter()
            .filter_map(|event| match event.record.payload {
                SessionLogEventPayload::ItemFinished { item } if user_text(&item).is_some() => {
                    Some(item)
                }
                _ => None,
            })
            .collect()
    }

    /// Yields until the log holds `request_id`'s user message, and returns every one it holds.
    pub(super) async fn until_user_item_logged(
        &self,
        session: &RigSession,
        request_id: &RequestId,
    ) -> Vec<Item> {
        loop {
            let logged = self.logged_user_items(session, request_id).await;
            if !logged.is_empty() {
                return logged;
            }
            tokio::task::yield_now().await;
        }
    }

    /// The user messages in the hub's typed view now, in place order.
    pub(super) async fn typed_user_items(&self, session: &RigSession) -> Vec<Item> {
        self.hub
            .subscribe_typed_items_live(&session.board)
            .await
            .expect("typed items")
            .snapshot
            .items
            .into_iter()
            .filter(|item| user_text(item).is_some())
            .collect()
    }

    /// Yields until the session owner runs no turn.
    pub(super) async fn until_owner_idle(&self, session: &RigSession) {
        while !matches!(
            self.supervisor
                .owner_session_snapshot_for_test(&session.target)
                .map(|snapshot| snapshot.turn),
            Some(SessionTurn::Idle)
        ) {
            tokio::task::yield_now().await;
        }
    }

    pub(super) async fn waiting(&self, session: &RigSession) -> Vec<WaitingEntry> {
        self.writer
            .waiting_prompts(&session.key)
            .await
            .expect("waiting prompts")
            .entries
    }

    /// Where a [`FixtureAgent::HeldOutput`] agent waits to be told to output; the case listens
    /// there before it prompts.
    pub(super) fn output_signal_path(&self) -> PathBuf {
        output_signal_path(&self.receipt)
    }

    /// The prompt texts a held-queue agent recorded, in order.
    pub(super) fn held_prompted_texts(&self) -> Vec<String> {
        std::fs::read_to_string(self.output_signal_path().with_file_name("prompts.jsonl"))
            .expect("recorded prompts")
            .lines()
            .map(|line| {
                let frame = serde_json::from_str(line).expect("frame");
                prompt_text(&frame).expect("prompt").to_owned()
            })
            .collect()
    }

    /// Runs `sql` on one of the rig's files through a connection of its own.
    pub(super) async fn alter_file(&self, name: &str, sql: &'static str) {
        let mut file = self.second_connection(name).await;
        sqlx::raw_sql(sql)
            .execute(&mut file)
            .await
            .expect("fixture change");
        sqlx::Connection::close(file).await.expect("close");
    }

    pub(super) async fn second_connection(&self, name: &str) -> sqlx::SqliteConnection {
        let path = self.root.path().join(name);
        <sqlx::SqliteConnection as sqlx::Connection>::connect(&format!(
            "sqlite://{}",
            path.display()
        ))
        .await
        .expect("second connection")
    }

    /// Stops the running turn as another client does, past the command owner, and returns once
    /// the session's owner is cancelling it.
    pub(super) async fn stop_from_another_client(&self, session: &RigSession) {
        self.route
            .cancel_active_turn(
                session.target.clone(),
                human(LOCAL_OWNER),
                collaboration_contracts::CancelTurn::Current,
            )
            .await
            .expect("the stop is admitted");
        while !matches!(
            self.supervisor
                .owner_session_snapshot_for_test(&session.target)
                .map(|snapshot| snapshot.turn),
            Some(SessionTurn::Cancelling { .. })
        ) {
            tokio::task::yield_now().await;
        }
    }

    /// Lets the fixture end what it holds behind `<receipt>.<name>`.
    pub(super) fn release(&self, name: &str) {
        node_test_fixture::release_fixture(&self.receipt, &format!(".{name}"))
            .expect("release file");
    }

    /// The frames the agent read with `method`, and with first prompt text `text` if named.
    pub(super) fn agent_read(&self, method: &str, text: Option<&str>) -> usize {
        agent_frame_list(&self.receipt)
            .iter()
            .filter(|frame| frame.get("method").and_then(Value::as_str) == Some(method))
            .filter(|frame| text.is_none_or(|text| prompt_text(frame) == Some(text)))
            .count()
    }

    /// The prompt texts of every `session/prompt` the agent read, in order.
    pub(super) fn prompted_texts(&self) -> Vec<String> {
        agent_frame_list(&self.receipt)
            .iter()
            .filter(|frame| frame.get("method").and_then(Value::as_str) == Some("session/prompt"))
            .filter_map(|frame| prompt_text(frame).map(str::to_owned))
            .collect()
    }

    /// Yields until the agent has read `count` frames with `method`.
    pub(super) async fn until_agent_read(&self, method: &str, count: usize) {
        while self.agent_read(method, None) < count {
            tokio::task::yield_now().await;
        }
    }

    /// Stops the command owner's tasks, the delivery route and the supervisor.
    pub(super) async fn shutdown(self) -> tempfile::TempDir {
        self.shutdown.cancel();
        self.route.shutdown_queue().await;
        self.supervisor
            .shutdown()
            .await
            .expect("supervisor shutdown");
        self.root
    }
}

/// The text a user message shows, or `None` for any other item.
pub(super) fn user_text(item: &Item) -> Option<&str> {
    match &item.body {
        ItemBody::User {
            body: UserBody::Message { text, .. },
        } => Some(text.text()),
        _ => None,
    }
}

/// The sender a user message names.
pub(super) fn user_sender(item: &Item) -> Option<&str> {
    match &item.body {
        ItemBody::User {
            body: UserBody::Message { sender, .. },
        } => Some(sender.as_str()),
        _ => None,
    }
}

pub(super) fn prompt_text(frame: &Value) -> Option<&str> {
    frame
        .pointer("/params/prompt/0/text")
        .and_then(Value::as_str)
}

/// Every frame the agent read. The fixture rewrites the whole receipt on each frame, so a read
/// can meet a half-written file; it is read again until it parses whole.
fn agent_frame_list(receipt: &Path) -> Vec<Value> {
    loop {
        match std::fs::read(receipt) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => panic!("receipt {}: {error}", receipt.display()),
            Ok(bytes) => {
                if let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes) {
                    return frames;
                }
            }
        }
        std::thread::yield_now();
    }
}

/// The adapter takes the approver from the stored session record: the local owner's.
async fn record_session(
    store: &Arc<tokio::sync::Mutex<ProviderOperationStore>>,
    session: &SessionRef,
    root: &Path,
) {
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: session.clone(),
            working_directory: ProviderWorkingDirectory::try_from(root.display().to_string())
                .expect("working directory"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: human(LOCAL_OWNER),
            approver: human(LOCAL_OWNER),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("session record");
}

/// Gives the session its log under the hub's key and lists it in the directory.
async fn log_session(
    writer: &SessionLogWriter,
    directory: &MapDirectory,
    session: SessionRef,
    index: usize,
) -> RigSession {
    let board = ProviderIdentity::session_to_board(&session).expect("board session");
    let key = session_log_key(&board);
    writer
        .ensure_session(&session_log_input(&board))
        .await
        .expect("session log");
    directory.entries.lock().expect("directory").insert(
        session_id(index),
        SessionDirectoryEntry {
            workspace_id: None,
            log_key: key.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
            running: true,
        },
    );
    RigSession {
        target: session,
        board,
        key,
    }
}
