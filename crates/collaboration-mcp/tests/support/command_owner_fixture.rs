//! Test fixture: the Router's real command owner (`SessionCommandService`) over one session's
//! real log, directory and release gate, for the session command tool tests. Only the agent
//! behind the session and Central's list are stand-ins: the agent always has a turn running,
//! so a queued prompt waits, and Central's list keeps every title it is given. Declared once by
//! the package's unit tests and once by its integration aggregate.

use std::sync::{Arc, Mutex, PoisonError};

use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, AgentTurn, CentralRefused,
    CentralSessionCommandPort, CommandAgentPort, CommandLimits, CommandServiceParts, ForkOutcome,
    ForkedChild, NoCommandSteps, PlacementOutcome, PortCall, RestoreOutcome, SessionCommandService,
    SessionFolder, StopOutcome,
};
use switchboard_session_events::SessionLogKey;
use switchboard_session_payloads::{ItemId, TurnId};
use switchboard_session_read_service::test_support::OneSessionReader;
use workspace_ids::CentralSessionId;

use crate::read_ticket_fixture::{MACHINE, ReadTicketFixture, v7};

/// The agent behind the session: a turn is always running.
struct AgentWithRunningTurn {
    restore_error: Option<RestoreOutcome>,
    refusal: Option<switchboard_session_payloads::CommandRefusalCode>,
    gate: Arc<switchboard_session_read_service::RevocationGate>,
    program: switchboard_session_calls::session_client::AgentProgram,
    loaded: std::sync::atomic::AtomicBool,
}

impl switchboard_session_ports::SessionFileSearch for AgentWithRunningTurn {
    fn find_files(
        &self,
        folder: String,
        query: String,
        _: switchboard_session_payloads::session_client::FileFilter,
        limit: u8,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> PortCall<'_, Option<switchboard_session_payloads::session_client::FileResults>> {
        use switchboard_session_payloads::session_client::{FileEntry, FileKind, FileResults};
        assert_eq!(
            (folder, query, limit),
            ("/work".to_owned(), "a".to_owned(), 50)
        );
        Box::pin(async {
            Some(FileResults::Found {
                entries: vec![FileEntry {
                    kind: FileKind::File,
                    path: "a.txt".to_owned(),
                }],
                truncated: false,
                stopped_by: None,
            })
        })
    }
}

impl CommandAgentPort for AgentWithRunningTurn {
    fn file_search(&self) -> Option<&dyn switchboard_session_ports::SessionFileSearch> {
        Some(self)
    }
    fn owns_machine(&self, person: &workspace_ids::PersonId) -> bool {
        person.as_str() == crate::read_ticket_fixture::OWNER
    }

    fn is_codex_session(&self, _: &SessionLogKey) -> bool {
        self.program == switchboard_session_payloads::session_client::AgentProgram::Codex
    }
    fn needs_approval(&self, _: &SessionLogKey, mode: &str) -> bool {
        mode == "bypassPermissions"
    }

    fn capabilities_for_client<'a>(
        &'a self,
        _: &'a SessionLogKey,
        driver: bool,
        owner: bool,
        open: bool,
    ) -> PortCall<'a, Option<switchboard_session_calls::session_client::SessionCapabilities>> {
        use switchboard_session_calls::session_client::*;
        Box::pin(async move {
            let can = |owner_only: bool, needs_open: bool| {
                let reason = if !driver {
                    ActionReason::NotDriver
                } else if owner_only && !owner {
                    ActionReason::NotOwner
                } else if self.program == AgentProgram::Codex {
                    ActionReason::RouterNotConnected
                } else if needs_open && !open {
                    ActionReason::NotOpen
                } else {
                    return ActionAvailability::Yes(Confirmed);
                };
                ActionAvailability::No(reason)
            };
            Some(SessionCapabilities {
                agent_program: self.program,
                agent_version: None,
                working_directory: (self.program != AgentProgram::Codex).then(|| "/work".into()),
                state: if self.loaded.load(std::sync::atomic::Ordering::Acquire) {
                    AgentLoadState::Loaded
                } else {
                    AgentLoadState::NotLoaded
                },
                current: SessionChoices {
                    mode: Some("plan".into()),
                    ..Default::default()
                },
                models: vec![],
                modes: vec![],
                skills: vec![],
                commands: vec![],
                skills_note: None,
                attachments: AttachmentLimits {
                    media_types: vec!["image/png".into()],
                    max_bytes: switchboard_session_payloads::session_client::MAX_ATTACHMENT_BYTES,
                    measured: self.program == AgentProgram::Claude,
                    max_count: 32,
                },
                can: SessionActions {
                    change_settings: can(true, true),
                    fork: can(true, false),
                    compact: can(false, true),
                    attach: can(false, true),
                    find_files: can(true, false),
                },
            })
        })
    }

    fn working_directory<'a>(&'a self, _: &'a SessionLogKey) -> PortCall<'a, SessionFolder> {
        Box::pin(async move {
            if self.refusal
                == Some(switchboard_session_payloads::CommandRefusalCode::RecordingBehind)
            {
                SessionFolder::StoreUnavailable
            } else if self.program == switchboard_session_calls::session_client::AgentProgram::Codex
            {
                SessionFolder::Missing
            } else {
                SessionFolder::Available("/work".into())
            }
        })
    }

    fn change_setting<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: &'a workspace_ids::PersonId,
        setting: switchboard_session_calls::session_client::ClientSetting,
        value: String,
        expected_model: Option<String>,
    ) -> PortCall<
        'a,
        Result<
            switchboard_session_calls::session_client::SessionChoices,
            switchboard_session_calls::session_client::SettingRefusal,
        >,
    > {
        use switchboard_session_calls::session_client::*;
        Box::pin(async move {
            match setting {
                ClientSetting::Model => {
                    if value == "revoke" {
                        self.gate.advance_allowance_generation(
                            &crate::read_ticket_fixture::workspace(1)
                                .parse()
                                .expect("workspace"),
                            2,
                        );
                    } else {
                        assert_eq!(value, "second");
                    }
                    Ok(SessionChoices {
                        model: Some(value),
                        ..Default::default()
                    })
                }
                ClientSetting::Effort => {
                    assert_eq!(expected_model.as_deref(), Some("second"));
                    Err(SettingRefusal {
                        setting,
                        reason: SettingReason::NotOffered,
                        detail: "effort removed".into(),
                    })
                }
                ClientSetting::Mode => match value.as_str() {
                    "silent" => Ok(SessionChoices::default()),
                    "other" => Ok(SessionChoices {
                        mode: Some("reported".into()),
                        ..Default::default()
                    }),
                    "unknown" => Err(SettingRefusal {
                        setting,
                        reason: SettingReason::NotKnown,
                        detail: "outcome unknown".into(),
                    }),
                    _ => panic!("must stop before mode"),
                },
            }
        })
    }

    fn compact_session<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _turn: &'a TurnId,
        _sender: switchboard_session_command_service::CommandSender,
    ) -> PortCall<'a, switchboard_session_command_service::CompactOutcome> {
        Box::pin(std::future::ready(
            switchboard_session_command_service::CompactOutcome::Unsupported,
        ))
    }
    fn save_control<'a>(
        &'a self,
        _: &'a SessionLogKey,
        _: switchboard_session_command_service::SessionControl,
    ) -> PortCall<'a, switchboard_session_command_service::ControlOutcome> {
        Box::pin(std::future::ready(
            switchboard_session_command_service::ControlOutcome::Lost,
        ))
    }
    fn check_saved_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _: switchboard_session_command_service::SavedSessionCommand,
    ) -> PortCall<
        'call,
        Result<
            (switchboard_session_command_service::SavedAdmission, u64),
            switchboard_session_payloads::CommandRefusalCode,
        >,
    > {
        if let Some(reason) = self.refusal {
            return Box::pin(std::future::ready(Err(reason)));
        }
        Box::pin(std::future::ready(Ok((
            switchboard_session_command_service::SavedAdmission::Allowed,
            0,
        ))))
    }

    fn live_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>> {
        Box::pin(async {
            Some(AgentLiveState {
                last_ended: None,
                loaded: true,
                turn: AgentTurn::Running("turn-running".parse::<TurnId>().ok()?),
                capabilities: Some(AgentCapabilities::default()),
            })
        })
    }

    fn start_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _turn_id: &'call TurnId,
        _prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        Box::pin(async { PlacementOutcome::Lost })
    }

    fn steer_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _turn_id: &'call TurnId,
        _prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        Box::pin(async { PlacementOutcome::Lost })
    }

    fn interrupt_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _turn_id: &'call TurnId,
    ) -> PortCall<'call, StopOutcome> {
        Box::pin(async { StopOutcome::Lost })
    }

    fn restore_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, RestoreOutcome> {
        Box::pin(async move {
            if let Some(reason) = &self.restore_error {
                return reason.clone();
            }
            if !self.loaded.swap(true, std::sync::atomic::Ordering::AcqRel) {
                RestoreOutcome::Restored
            } else {
                RestoreOutcome::Lost { detail: None }
            }
        })
    }

    fn fork_session<'call>(
        &'call self,
        _person: &'call workspace_ids::PersonId,
        _session: &'call SessionLogKey,
        _cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome> {
        Box::pin(async { ForkOutcome::Unsupported })
    }
}

/// Central's list: every title the command owner published to it, in order.
#[derive(Default)]
pub(crate) struct CentralTitles(Mutex<Vec<String>>);

impl CentralTitles {
    pub(crate) fn published(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl CentralSessionCommandPort for CentralTitles {
    fn end_session<'a>(
        &'a self,
        _session: &'a SessionLogKey,
        _generation: workspace_ids::AttachmentGeneration,
    ) -> PortCall<'a, Result<switchboard_session_command_service::ArchiveOutcome, CentralRefused>>
    {
        Box::pin(std::future::ready(Err(CentralRefused(
            "end unavailable".into(),
        ))))
    }

    fn publish_title<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(title.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn fork_binding<'call>(
        &'call self,
        _child: &'call ForkedChild,
    ) -> PortCall<'call, Result<Option<CentralSessionId>, CentralRefused>> {
        Box::pin(async { Err(CentralRefused("no forks in this fixture".to_owned())) })
    }
}

/// The Router's real command owner over `session`'s log and directory, released through
/// `feed`'s gate on `feed`'s clock, publishing titles to `central`.
pub(crate) fn command_owner(
    session: &OneSessionReader,
    feed: &ReadTicketFixture,
    central: Arc<CentralTitles>,
) -> SessionCommandService {
    command_owner_for(
        session,
        feed,
        central,
        switchboard_session_calls::session_client::AgentProgram::Claude,
        true,
        None,
        None,
    )
}

pub(crate) fn command_owner_for(
    session: &OneSessionReader,
    feed: &ReadTicketFixture,
    central: Arc<CentralTitles>,
    program: switchboard_session_calls::session_client::AgentProgram,
    loaded: bool,
    restore_error: Option<RestoreOutcome>,
    refusal: Option<switchboard_session_payloads::CommandRefusalCode>,
) -> SessionCommandService {
    SessionCommandService::new(CommandServiceParts {
        writer: session.writer(),
        directory: session.directory(),
        gate: Arc::clone(feed.gate.gate()),
        agent: Arc::new(AgentWithRunningTurn {
            refusal,
            gate: Arc::clone(feed.gate.gate()),
            program,
            restore_error,
            loaded: std::sync::atomic::AtomicBool::new(loaded),
        }),
        central,
        clock: feed.clock.clone(),
        machine_id: MACHINE.parse().expect("machine"),
        router_run_id: v7(0xf9a2).parse().expect("run"),
        limits: CommandLimits::default(),
        steps: Arc::new(NoCommandSteps),
    })
}
