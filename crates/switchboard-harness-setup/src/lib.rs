//! Puts the Router's servers and rules into the settings of the programs that a person opens,
//! and takes them out again. It changes only our entries and writes down which they are.
mod codex_settings;
mod harness_setup;
mod json_settings;
mod json_text;
mod owner_file;
mod personal_settings;
mod program_ports;
mod server_kind;
mod setup_record;
mod setup_report;
mod toml_text;

pub use harness_setup::{HarnessSetup, SetupOutcome, SetupProblem, SetupReason};
pub use personal_settings::{HarnessProgram, PersonalSettings};
pub use program_ports::{
    ClaudeCommand, ClaudeServers, CodexCommand, CodexDecision, CodexRuleCheck, NoClaude, Program,
};
pub use setup_record::{RecordError, is_enabled};
pub use setup_report::{
    Entry, EntryState, ProgramReport, check_codex_rules, entries_for_dotfiles,
    plain_claude_servers, report,
};
