//! The crash child of the command owner's kill tests (V29, V31, V36, V39). It runs the real
//! `SessionCommandService` on the real session log file with a made-up agent and a stand-in for
//! Central that write every effect to an append-only file, forced to disk before the call
//! returns, then runs one scenario and aborts the process outright at the named step.
//!
//! Right before the abort it forces two files the parent reads: the kill marker, holding
//! exactly the name of the step it was killed at, so no other failure can pass for the kill;
//! and the durability settings its own writer connection reported when it was opened (V36).
//!
//! Environment: `COMMAND_CHILD_FOLDER` (the log's folder), `COMMAND_CHILD_EFFECTS` (the
//! effects file), `COMMAND_CHILD_MARKER` (the kill marker), `COMMAND_CHILD_DURABILITY` (the
//! writer's settings when opened), `COMMAND_CHILD_POST_COMMIT` (the writer connection's
//! settings read right after a confirmed save, for `durable`), `COMMAND_CHILD_SCENARIO`
//! (`auto`, `queue`, `handback`, `rename`, `stage`, `fork`, `delete`, `pullback`, `repair`, `ask`,
//! `pending` or `durable`), `COMMAND_CHILD_KILL_AT` (a `CommandStep` name; one of the child's
//! own cuts: `BeforeSubmit`, `AfterRestartRepair`, `BeforeChange`, `AfterQuestions`,
//! `PendingSave`, `AfterCommittedSave`; or a cut inside a save, `<save>:<fault point>`, see
//! `save_cuts`), and for `ask` `COMMAND_CHILD_ANSWERS` (the answers file) and
//! `COMMAND_CHILD_QUESTIONS` (how many to ask).
//!
//! Argument `--unforced-control` (V36's sensitivity control only): forcing is turned off on the
//! writer connection before any save, so the saves complete unforced as a wrong build's would.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a crash child fails loudly on a broken setup; the parent reads its exit"
)]

#[path = "session_command_child/save_cuts.rs"]
mod save_cuts;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, CommandAction, CommandEnding, CommandRequest,
    CommandResponse, FinalizeStageRequest, PromptPart, PromptSettings, ReadContractVersion,
    RequestStatusOutcome, RequestStatusRequest, RequestStatusResponse, StageResponse, StagedVerb,
};
use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, AgentTurn, CentralRefused,
    CentralSessionCommandPort, CommandAgentPort, CommandLimits, CommandServiceParts, CommandStep,
    CommandStepProbe, ForkOutcome, ForkedChild, HubPlacement, PlacementOutcome, PortCall,
    RestoreOutcome, SessionCommandService, StopOutcome, sha256_hex,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::{
    CommandEvent, CommandReceipt, ReceiptAction, SessionLogDurability, SessionLogEventPayload,
    SessionLogKey, SessionLogSessionInput, SessionLogStore,
};
use switchboard_session_payloads::{ItemId, ItemOrder, TurnId};
use switchboard_session_ports::{
    SessionCommandPort, TicketAuthorityFloors,
    test_support::{drive_grant, fixture_feed_epoch, workspace_ticket_reader},
};
use switchboard_session_read_service::{
    DirectoryLookup, ReadSessionDirectory, RevocationGate, SessionDirectoryEntry,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{
    AttachmentGeneration, CentralSessionId, RequestId, SessionId, SessionReadAddress,
};

/// The values the parent test uses too, so a resend after the kill is the same request.
const MACHINE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0001";
const RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0002";
const START_MS: i64 = 1_796_000_000_000;
const SESSION: &str = "killed";
const PERSON: &str = "01a22cde-9655-7901-9dfd-3bd58f3b1002";
const WORKSPACE: &str = "01a22cde-9655-7901-9dfd-3bd58f3b2001";
const FORKED_CHILD: &str = "forked-child";

/// Appends `line` to the file named by `variable`, forced to disk before it returns.
fn append_forced(variable: &str, line: &str) {
    let path = std::env::var_os(variable).expect("file named");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(PathBuf::from(path))
        .expect("file opened");
    writeln!(file, "{line}").expect("line written");
    file.sync_all().expect("line forced");
}

/// Replaces the file named by `variable` with `text`, forced to disk before it returns.
fn write_forced(variable: &str, text: &str) {
    let path = std::env::var_os(variable).expect("file named");
    let mut file = std::fs::File::create(PathBuf::from(path)).expect("file created");
    file.write_all(text.as_bytes()).expect("text written");
    file.sync_all().expect("text forced");
}

fn effect(line: &str) {
    append_forced("COMMAND_CHILD_EFFECTS", line);
}

/// The settings the writer's own connection reported when the child opened it, before the
/// writer took that connection over.
static WRITER_DURABILITY: OnceLock<String> = OnceLock::new();

/// One line per durability setting, as the parent reads them.
fn durability_lines(durability: &SessionLogDurability) -> String {
    format!(
        "journal_mode={}\nsynchronous={}\nfullfsync={}\ncheckpoint_fullfsync={}\n",
        durability.journal_mode,
        durability.synchronous,
        u8::from(durability.fullfsync),
        u8::from(durability.checkpoint_fullfsync),
    )
}

/// Forces the writer's settings and the kill marker naming `cut`, then aborts the process.
fn abort_at(cut: &str) -> ! {
    write_forced(
        "COMMAND_CHILD_DURABILITY",
        WRITER_DURABILITY.get().map_or("", String::as_str),
    );
    write_forced("COMMAND_CHILD_MARKER", cut);
    std::process::abort();
}

struct KillAt(String);

impl CommandStepProbe for KillAt {
    fn reached(&self, step: CommandStep) {
        save_cuts::follow_step(step);
        let step = format!("{step:?}");
        if step == self.0 {
            abort_at(&step);
        }
    }
}

struct EffectAgent {
    hand_back: bool,
    running: Mutex<Option<TurnId>>,
    next_place: Mutex<u64>,
}

impl CommandAgentPort for EffectAgent {
    fn check_saved_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Result<(), switchboard_session_payloads::CommandRefusalCode>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn live_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>> {
        let running = self.running.lock().expect("agent").clone();
        Box::pin(async move {
            Some(AgentLiveState {
                last_ended: None,
                loaded: true,
                turn: running.map_or(AgentTurn::Idle, AgentTurn::Running),
                capabilities: AgentCapabilities {
                    steer: true,
                    fork: true,
                },
            })
        })
    }

    fn start_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        if self.hand_back {
            return Box::pin(async {
                PlacementOutcome::NotNow(
                    switchboard_session_payloads::CommandRefusalCode::TurnRunning,
                )
            });
        }
        effect(&format!("start {}", prompt.request_id));
        *self.running.lock().expect("agent") = Some(turn_id.clone());
        let mut next = self.next_place.lock().expect("agent");
        let place = ItemOrder::from(*next);
        *next += 1;
        let turn_id = turn_id.clone();
        let item_id = prompt.item_id.clone();
        let first_seen_at_ms = prompt.user_message.first_seen_at_ms;
        Box::pin(async move {
            PlacementOutcome::Placed(HubPlacement {
                turn_id,
                place,
                live_place: place,
                item_id,
                first_seen_at_ms,
            })
        })
    }

    fn steer_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        self.start_turn(session, turn_id, prompt)
    }

    fn interrupt_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        turn_id: &'call TurnId,
    ) -> PortCall<'call, StopOutcome> {
        effect(&format!("interrupt {}", turn_id.as_str()));
        Box::pin(async { StopOutcome::Sent })
    }

    fn restore_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, RestoreOutcome> {
        Box::pin(async { RestoreOutcome::Restored })
    }

    fn fork_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome> {
        effect("fork");
        Box::pin(async {
            ForkOutcome::Forked {
                child_session_id: FORKED_CHILD.parse().expect("child id"),
            }
        })
    }
}

struct EffectCentral;

impl CentralSessionCommandPort for EffectCentral {
    fn publish_title<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        effect(&format!("publish {title}"));
        Box::pin(async { Ok(()) })
    }

    fn register_forked_session<'call>(
        &'call self,
        _child: &'call ForkedChild,
    ) -> PortCall<'call, Result<CentralSessionId, CentralRefused>> {
        effect("register");
        Box::pin(async {
            Ok("01a22cde-9655-7901-9dfd-3bd58f3b3001"
                .parse()
                .expect("central id"))
        })
    }
}

struct OneSession(BTreeMap<SessionId, SessionDirectoryEntry>);

impl ReadSessionDirectory for OneSession {
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry> {
        let found = self.0.get(session_id).cloned();
        Box::pin(async move { found })
    }

    fn address_of<'call>(
        &'call self,
        _log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        Box::pin(async { None })
    }
}

fn request_id(number: u64) -> RequestId {
    format!("01a22cde-9655-7901-9dfd-{:012x}", 0x5000_0000_u64 + number)
        .parse()
        .expect("request id")
}

fn command(address: &SessionReadAddress, number: u64, action: CommandAction) -> CommandRequest {
    let request_id = request_id(number);
    CommandRequest {
        address: address.clone(),
        read_version: ReadContractVersion::FIRST,
        display_alias: Some(format!("row-{request_id}")),
        request_id,
        sender_sequence: None,
        expires_at_ms: u64::try_from(START_MS).expect("start") + 3_600_000,
        action,
    }
}

fn main() {
    let folder = PathBuf::from(std::env::var_os("COMMAND_CHILD_FOLDER").expect("folder"));
    let scenario = std::env::var("COMMAND_CHILD_SCENARIO").expect("scenario");
    let kill_at = std::env::var("COMMAND_CHILD_KILL_AT").expect("kill point");
    let unforced_control = std::env::args().any(|argument| argument == "--unforced-control");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(run(folder, &scenario, kill_at, unforced_control));
}

async fn run(folder: PathBuf, scenario: &str, kill_at: String, unforced_control: bool) {
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(START_MS).expect("time"),
    ));
    // The writer is opened as `SessionLogWriter::open` opens it, with the settings its own
    // connection reports read first, for the kill marker's sibling (V36).
    let mut store = SessionLogStore::open(&folder.join("session-log.sqlite"))
        .await
        .expect("store");
    let durability = store.durability().await.expect("durability");
    WRITER_DURABILITY
        .set(durability_lines(&durability))
        .expect("read once");
    if unforced_control {
        store.stop_forcing_commits().await.expect("forcing off");
    }
    if let Some(probe) = save_cuts::probe(&kill_at) {
        store = store.with_probe(probe);
    }
    let (writer, task) = SessionLogWriter::with_store(
        store,
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    );
    save_cuts::open_save(save_cuts::RESTART_REPAIR);
    writer.run_startup_recovery().await.expect("repair");
    save_cuts::close_save();
    if kill_at == "AfterRestartRepair" {
        abort_at(&kill_at);
    }
    tokio::spawn(task.run(CancellationToken::new()));
    let key = SessionLogKey::new(format!("service/endpoint/{SESSION}"));
    writer
        .ensure_session(&SessionLogSessionInput {
            session_key: key.clone(),
            agent_kind: None,
            agent_session_id: None,
        })
        .await
        .expect("session");
    let central: CentralSessionId = writer.mint_event_id().as_str().parse().expect("central");
    let shared = WORKSPACE.parse().expect("workspace");
    writer
        .bind_registration(&key, &central, Some(&shared))
        .await
        .expect("bind");
    let session_id: SessionId = SESSION.parse().expect("session id");
    let directory = OneSession(BTreeMap::from([(
        session_id.clone(),
        SessionDirectoryEntry {
            workspace_id: Some(shared.clone()),
            log_key: key.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
            running: true,
        },
    )]));
    let gate = Arc::new(RevocationGate::new(
        Arc::clone(&clock) as Arc<dyn RuntimeClock>
    ));
    let driver = PERSON.parse().expect("person");
    gate.record_organization(1, Some(true));
    gate.record_person(&driver, 1, Some(true));
    gate.record_membership(&driver, &shared, 1, Some(true));
    gate.record_allowance(&shared, 1, Some(true));
    gate.ticket_key_published(
        switchboard_session_ports::test_support::FIXTURE_TICKET_KID
            .parse()
            .expect("kid"),
    );
    gate.authority_ready(fixture_feed_epoch());
    let queues_behind_a_turn = matches!(
        scenario,
        "queue" | "handback" | "delete" | "pullback" | "pending" | "durable"
    );
    let agent = Arc::new(EffectAgent {
        hand_back: scenario == "handback",
        running: Mutex::new(queues_behind_a_turn.then(|| "turn-running".parse().expect("turn"))),
        next_place: Mutex::new(1),
    });
    let service = SessionCommandService::new(CommandServiceParts {
        writer: Arc::clone(&writer),
        directory: Arc::new(directory),
        gate,
        agent: agent.clone(),
        central: Arc::new(EffectCentral),
        clock: Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        machine_id: MACHINE.parse().expect("machine"),
        router_run_id: RUN.parse().expect("run"),
        limits: CommandLimits::default(),
        steps: Arc::new(KillAt(kill_at.clone())),
    });
    let sender = workspace_ticket_reader(
        PERSON.parse().expect("person"),
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        vec![drive_grant(shared, 1, 1)],
    )
    .expect("sender");
    let address = SessionReadAddress {
        machine_id: MACHINE.parse().expect("machine"),
        session_id,
        attachment_generation: AttachmentGeneration::INITIAL,
    };
    if kill_at == "BeforeSubmit" {
        abort_at(&kill_at);
    }
    let child = ChildRun {
        writer: &writer,
        service: &service,
        sender: &sender,
        address: &address,
        kill_at: &kill_at,
    };
    if scenario == "handback" {
        queue_waits(&service, &sender, &address).await;
        let turn = agent.running.lock().expect("agent").take().expect("busy");
        service.turn_ended(&key, &turn).await;
    } else {
        child.play(scenario).await;
    }
}

/// What a scenario drives: the writer, the command owner over it and the sender's address.
struct ChildRun<'run> {
    writer: &'run SessionLogWriter,
    service: &'run SessionCommandService,
    sender: &'run switchboard_session_ports::VerifiedReadPrincipal,
    address: &'run SessionReadAddress,
    kill_at: &'run str,
}

impl ChildRun<'_> {
    /// Aborts at `cut` when it is the kill point the parent asked for.
    fn cut(&self, cut: &str) {
        if self.kill_at == cut {
            abort_at(cut);
        }
    }

    async fn submit(&self, number: u64, action: CommandAction) -> CommandResponse {
        self.service
            .submit_command(self.sender, command(self.address, number, action))
            .await
    }

    async fn play(&self, scenario: &str) {
        let (service, sender, address) = (self.service, self.sender, self.address);
        match scenario {
            "auto" => {
                save_cuts::open_save(save_cuts::CLAIM_SAVE);
                let action = CommandAction::AutoPrompt {
                    parts: text("first"),
                    settings: PromptSettings::unchanged(),
                };
                self.submit(1, action).await;
            }
            "queue" => {
                queue_waits(service, sender, address).await;
            }
            "delete" => {
                let version = queue_waits(service, sender, address).await;
                self.cut("BeforeChange");
                let action = CommandAction::DeleteQueued {
                    target_request_id: request_id(1),
                    expected_version: version,
                };
                self.submit(2, action).await;
            }
            "pullback" => {
                let version = queue_waits(service, sender, address).await;
                save_cuts::open_save(save_cuts::PULL_BACK_SAVE);
                let action = CommandAction::PullBackQueued {
                    target_request_id: request_id(1),
                    expected_version: version,
                };
                self.submit(2, action).await;
            }
            // The kill comes in or right after the startup repair; nothing is asked of the owner.
            "repair" => {}
            "ask" => {
                ask(service, sender, address).await;
                self.cut("AfterQuestions");
            }
            "pending" => self.pending().await,
            "durable" => self.durable().await,
            "rename" => {
                let action = CommandAction::RenameSession {
                    title: "Release prep".into(),
                };
                self.submit(1, action).await;
            }
            "fork" => {
                let action = CommandAction::ForkSession { cut_item_id: None };
                self.submit(1, action).await;
            }
            "stage" => stage(service, sender, address).await,
            other => panic!("unknown scenario {other}"),
        }
    }

    /// A receipt queued behind the running turn and confirmed, then a second receipt handed to
    /// the writer and never run: the abort comes before this thread yields, so the writer's
    /// task never takes it up.
    async fn pending(&self) {
        queue_waits(self.service, self.sender, self.address).await;
        let pending = self.writer.new_command_event(
            request_id(2).as_str(),
            SessionLogEventPayload::Command {
                command: CommandEvent::Received {
                    receipt: CommandReceipt {
                        sender: PERSON.parse().expect("person"),
                        content_sha256: sha256_hex(b"never saved"),
                        action: ReceiptAction::ResumeQueue,
                    },
                },
            },
        );
        let _pending = self
            .writer
            .submit_events(
                SessionLogKey::new(format!("service/endpoint/{SESSION}")),
                None,
                vec![pending],
            )
            .expect("handed to the writer");
        self.cut("PendingSave");
    }

    /// V36: a receipt queued behind the running turn and confirmed, so its commit completed;
    /// then the settings of the very connection that committed it, read on it at once and
    /// forced beside the marker before the kill.
    async fn durable(&self) {
        queue_waits(self.service, self.sender, self.address).await;
        let after_commit = self
            .writer
            .live_durability()
            .await
            .expect("the writer connection's settings");
        write_forced(
            "COMMAND_CHILD_POST_COMMIT",
            &durability_lines(&after_commit),
        );
        self.cut("AfterCommittedSave");
    }
}

fn text(words: &str) -> Vec<PromptPart> {
    vec![PromptPart::Text {
        text: words.to_owned(),
    }]
}

/// Queues request 1 behind the running turn; the version its answer names.
async fn queue_waits(
    service: &SessionCommandService,
    sender: &switchboard_session_ports::VerifiedReadPrincipal,
    address: &SessionReadAddress,
) -> NonZeroU32 {
    let action = CommandAction::QueuePrompt {
        parts: text("waits"),
        settings: PromptSettings::unchanged(),
    };
    match service
        .submit_command(sender, command(address, 1, action))
        .await
    {
        CommandResponse::Answered {
            ending: CommandEnding::Queued { version, .. },
            ..
        } => version,
        other => panic!("request 1 waits behind the running turn: {other:?}"),
    }
}

/// Asks what happened to request 1 as many times as the parent says, forcing each answer's
/// standing to the answers file.
async fn ask(
    service: &SessionCommandService,
    sender: &switchboard_session_ports::VerifiedReadPrincipal,
    address: &SessionReadAddress,
) {
    let questions: usize = std::env::var("COMMAND_CHILD_QUESTIONS")
        .expect("questions")
        .parse()
        .expect("a count");
    for _ in 0..questions {
        let answer = service
            .query_request_status(
                sender,
                RequestStatusRequest {
                    address: address.clone(),
                    read_version: ReadContractVersion::FIRST,
                    request_id: request_id(1),
                },
            )
            .await;
        let line = match answer {
            RequestStatusResponse::Answered {
                outcome: RequestStatusOutcome::OnRecord { standing, .. },
                ..
            } => format!("{standing:?}"),
            other => format!("{other:?}"),
        };
        append_forced("COMMAND_CHILD_ANSWERS", &line);
    }
}

async fn stage(
    service: &SessionCommandService,
    sender: &switchboard_session_ports::VerifiedReadPrincipal,
    address: &SessionReadAddress,
) {
    const BODY: &str = "a pasted log, sent in pieces";
    let begun = service
        .begin_stage(
            sender,
            BeginStageRequest {
                address: address.clone(),
                read_version: ReadContractVersion::FIRST,
                request_id: request_id(1),
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: u64::try_from(START_MS).expect("start") + 3_600_000,
                verb: StagedVerb::Auto,
                settings: PromptSettings::unchanged(),
                encoded_len: NonZeroU64::new(u64::try_from(BODY.len()).expect("len"))
                    .expect("positive"),
                sha256_hex: sha256_hex(BODY.as_bytes()),
                media_type: "text/plain".into(),
                name: "paste.txt".into(),
                is_text: true,
            },
        )
        .await;
    let StageResponse::Staging { stage_id, .. } = begun else {
        panic!("staging: {begun:?}");
    };
    service
        .append_stage_piece(
            sender,
            AppendStagePieceRequest {
                address: address.clone(),
                read_version: ReadContractVersion::FIRST,
                stage_id: stage_id.clone(),
                offset: 0,
                piece: BODY.into(),
            },
        )
        .await;
    service
        .finalize_stage(
            sender,
            FinalizeStageRequest {
                address: address.clone(),
                read_version: ReadContractVersion::FIRST,
                stage_id,
            },
        )
        .await;
}
