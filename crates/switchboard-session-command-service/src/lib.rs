//! The Router's command owner (M19) and session actions (M21): one owner per session decides
//! every prompt, steer, queue change, interrupt, rename and fork in order, keeps their receipts
//! as events in the session's log (D33), and calls the agent only through
//! [`CommandAgentPort`] and Central only through [`CentralSessionCommandPort`], never inside a
//! save. It serves no network itself; the Host wires its ports.

mod account_switch;
pub use account_switch::AccountSwitchRuntime;
mod agent_output_correlation;
mod agent_output_watch;
mod attachment_upload;
mod body_range_read;
mod command_core;
mod command_observation;
mod command_ports;
mod command_service;
mod command_steps;
mod command_values;
mod content_digest;
mod file_searches;
mod fork_save;
mod lifecycle_commands;
mod owner_state_machine;
mod prompt_commands;
mod prompt_delivery;
mod queue_commands;
mod queue_dispatch;
mod queued_authority;
mod refusals;
mod saved_answer;
mod session_actions;
mod session_client;
mod stage_flow;
mod stage_reservations;
mod stop_and_status;
mod turn_end_watches;

pub use command_core::{CommandLimits, CommandServiceParts};
pub use command_ports::{
    AgentCapabilities, AgentLiveState, AgentPrompt, AgentTurn, ArchiveOutcome, CentralRefused,
    CentralSessionCommandPort, CommandAgentPort, CommandSender, CompactOutcome, ControlOutcome,
    ForkOutcome, ForkedChild, HubPlacement, PlacementOutcome, PortCall, PromptUserMessage,
    RestoreOutcome, SessionControl, SessionFolder, StopOutcome, TurnEnding,
};
pub use command_service::SessionCommandService;
pub use command_steps::{CommandStep, CommandStepProbe, NoCommandSteps};
pub use command_values::next_move;
pub use content_digest::{command_digest, manifest_digest, sha256_hex};
pub use switchboard_session_calls::side_fork::{SideAnswer, SideOperation};
pub use switchboard_session_ports::SessionFileSearch;
pub use turn_end_watches::{TurnEndRequests, TurnEndWatches, turn_end_channel};

pub use command_ports::{SavedAdmission, SavedSessionCommand};
