//! `agent-collaboration request`: the command-line form of the request-status tool (#16).
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::outgoing_write_tools::{
    RequestId, RequestStatusArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The request commands this build carries.
pub(crate) const REQUEST_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "status",
    removed_inputs: RequestStatusArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration request",
    bin_name = "agent-collaboration request",
    arg_required_else_help = true
)]
struct RequestArguments {
    #[command(subcommand)]
    operation: RequestCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum RequestCommand {
    /// What became of one of your own writes: in outbox, sent, answered, refused or ended.
    Status(StatusArguments),
}

#[derive(Args)]
struct StatusArguments {
    request_id: RequestId,
    /// The workspace the write went to.
    #[arg(long)]
    workspace_id: WorkspaceId,
}

/// Runs one request command through the collaboration API socket and returns the exit code.
pub(crate) fn run_request_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<RequestArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        RequestCommand::Status(status) => run_link_call(
            args.options,
            |caller_session_id| RequestStatusArguments {
                caller_session_id,
                request_id: status.request_id,
                workspace_id: status.workspace_id,
            },
            |client, input| async move { client.request_status(input).await },
        ),
    }
}
