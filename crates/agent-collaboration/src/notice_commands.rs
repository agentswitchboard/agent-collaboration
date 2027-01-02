//! `agent-collaboration notice`: the command-line form of the board-notice cadence tool, which
//! the Router serves on its coordination endpoint.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_coordination_ports::notice_tools::{
    NoticeCadence, NoticeCadenceSetArguments, RequestId,
};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The notice commands this build carries.
pub(crate) const NOTICE_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "cadence-set",
    removed_inputs: NoticeCadenceSetArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration notice",
    bin_name = "agent-collaboration notice",
    arg_required_else_help = true
)]
struct NoticeArguments {
    #[command(subcommand)]
    operation: NoticeCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum NoticeCommand {
    /// Set how often Central writes board notices into this session, across every workspace.
    CadenceSet(CadenceSetArguments),
}

#[derive(Args)]
struct CadenceSetArguments {
    /// m10 (every 10 minutes, the default), m25 or m55.
    #[arg(long, value_parser = parse_cadence, value_name = "m10|m25|m55")]
    cadence: NoticeCadence,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one notice command through the collaboration API socket and returns the exit code.
pub(crate) fn run_notice_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<NoticeArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        NoticeCommand::CadenceSet(set) => run_link_call(
            args.options,
            |caller_session_id| NoticeCadenceSetArguments {
                caller_session_id,
                cadence: set.cadence,
                request_id: set.request_id,
            },
            |client, input| async move { client.notice_cadence_set(input).await },
        ),
    }
}

/// The tool's own cadence names, and only those.
fn parse_cadence(value: &str) -> Result<NoticeCadence, String> {
    match value {
        "m10" => Ok(NoticeCadence::M10),
        "m25" => Ok(NoticeCadence::M25),
        "m55" => Ok(NoticeCadence::M55),
        _ => Err(format!("unknown cadence {value:?}: use m10, m25 or m55")),
    }
}

#[cfg(test)]
#[path = "notice_commands_test.rs"]
mod tests;
