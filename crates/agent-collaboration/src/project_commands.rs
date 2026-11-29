//! `agent-collaboration project`: the command-line forms of the project tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{
    ProjectId, ProjectShowArguments, WorkspaceId,
};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The project commands this build carries; every other `project` subcommand stays retired.
pub(crate) const PROJECT_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "show",
    removed_inputs: ProjectShowArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration project",
    bin_name = "agent-collaboration project",
    arg_required_else_help = true
)]
struct ProjectArguments {
    #[command(subcommand)]
    operation: ProjectCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum ProjectCommand {
    /// Read one project from Central.
    Show(ShowArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
}

/// Runs one project command through the collaboration API socket and returns the exit code.
pub(crate) fn run_project_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<ProjectArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        ProjectCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| ProjectShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                project_id: show.project_id,
            },
            |client, input| async move { client.project_show(input).await },
        ),
    }
}
