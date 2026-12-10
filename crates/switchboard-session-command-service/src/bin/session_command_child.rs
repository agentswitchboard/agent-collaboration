//! The crash child of the command owner's kill tests (V29, V39). It runs the real
//! `SessionCommandService` on the real session log file with a made-up agent and a stand-in for
//! Central that write every effect to an append-only file, forced to disk before the call
//! returns, then runs one scenario and aborts the process outright at the named step.
//!
//! Environment: `COMMAND_CHILD_FOLDER` (the log's folder), `COMMAND_CHILD_EFFECTS` (the
//! effects file), `COMMAND_CHILD_SCENARIO` (`auto`, `queue`, `rename`, `stage` or `fork`) and
//! `COMMAND_CHILD_KILL_AT` (a `CommandStep` name, or `BeforeSubmit`).
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a crash child fails loudly on a broken setup; the parent reads its exit"
)]

use std::collections::BTreeMap;
use std::io::Write as _;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, CommandAction, CommandRequest,
    FinalizeStageRequest, PromptPart, PromptSettings, ReadContractVersion, StageResponse,
    StagedVerb,
};
use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, CentralRefused, CentralSessionCommandPort,
    CommandAgentPort, CommandLimits, CommandServiceParts, CommandStep, CommandStepProbe,
    ForkOutcome, ForkedChild, PlacementOutcome, PortCall, RestoreOutcome, SessionCommandService,
    StopOutcome, sha256_hex,
};
use switchboard_session_events::{RecordingBudget, SessionLogWriter};
use switchboard_session_log::{SessionLogKey, SessionLogSessionInput};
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

fn effect(line: &str) {
    let path = std::env::var_os("COMMAND_CHILD_EFFECTS").expect("effects file");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(PathBuf::from(path))
        .expect("effects");
    writeln!(file, "{line}").expect("effect written");
    file.sync_all().expect("effect forced");
}

struct KillAt(String);

impl CommandStepProbe for KillAt {
    fn reached(&self, step: CommandStep) {
        if format!("{step:?}") == self.0 {
            std::process::abort();
        }
    }
}

struct EffectAgent {
    running: Mutex<Option<TurnId>>,
    next_place: Mutex<u64>,
}

impl CommandAgentPort for EffectAgent {
    fn live_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>> {
        let running = self.running.lock().expect("agent").clone();
        Box::pin(async move {
            Some(AgentLiveState {
                loaded: true,
                running_turn: running,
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
        effect(&format!("start {}", prompt.request_id));
        *self.running.lock().expect("agent") = Some(turn_id.clone());
        let mut next = self.next_place.lock().expect("agent");
        let place = ItemOrder::from(*next);
        *next += 1;
        let turn_id = turn_id.clone();
        Box::pin(async move { PlacementOutcome::Placed { turn_id, place } })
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
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(run(folder, &scenario, kill_at));
}

async fn run(folder: PathBuf, scenario: &str, kill_at: String) {
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(START_MS).expect("time"),
    ));
    let (writer, task) = SessionLogWriter::open(
        &folder.join("session-log.sqlite"),
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    )
    .await
    .expect("writer");
    writer.run_startup_recovery().await.expect("repair");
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
            log_key: key,
            attachment_generation: AttachmentGeneration::INITIAL,
            running: true,
        },
    )]));
    let gate = Arc::new(RevocationGate::new(
        Arc::clone(&clock) as Arc<dyn RuntimeClock>
    ));
    gate.authority_ready(fixture_feed_epoch());
    let agent = EffectAgent {
        running: Mutex::new((scenario == "queue").then(|| "turn-running".parse().expect("turn"))),
        next_place: Mutex::new(1),
    };
    let service = SessionCommandService::new(CommandServiceParts {
        writer,
        directory: Arc::new(directory),
        gate,
        agent: Arc::new(agent),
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
        std::process::abort();
    }
    let text = |words: &str| {
        vec![PromptPart::Text {
            text: words.to_owned(),
        }]
    };
    match scenario {
        "auto" => {
            let action = CommandAction::AutoPrompt {
                parts: text("first"),
                settings: PromptSettings::unchanged(),
            };
            service
                .submit_command(&sender, command(&address, 1, action))
                .await;
        }
        "queue" => {
            let action = CommandAction::QueuePrompt {
                parts: text("waits"),
                settings: PromptSettings::unchanged(),
            };
            service
                .submit_command(&sender, command(&address, 1, action))
                .await;
        }
        "rename" => {
            let action = CommandAction::RenameSession {
                title: "Release prep".into(),
            };
            service
                .submit_command(&sender, command(&address, 1, action))
                .await;
        }
        "fork" => {
            let action = CommandAction::ForkSession { cut_item_id: None };
            service
                .submit_command(&sender, command(&address, 1, action))
                .await;
        }
        "stage" => stage(&service, &sender, &address).await,
        other => panic!("unknown scenario {other}"),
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
