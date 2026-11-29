//! `agent-collaboration workspace`: the command-line form of the workspace directory tool.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::WorkspaceListArguments;

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The workspace commands this build carries; every other `workspace` subcommand stays
/// retired.
pub(crate) const WORKSPACE_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "list",
    removed_inputs: WorkspaceListArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration workspace",
    bin_name = "agent-collaboration workspace",
    arg_required_else_help = true
)]
struct WorkspaceArguments {
    #[command(subcommand)]
    operation: WorkspaceCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum WorkspaceCommand {
    /// List one page of the workspaces Central allows this Mac to serve.
    List(ListArguments),
}

#[derive(Args)]
struct ListArguments {
    /// Also list archived workspaces.
    #[arg(long)]
    include_archived: bool,
    #[command(flatten)]
    page: ListPageArguments,
}

/// Runs one workspace command through the collaboration API socket and returns the exit code.
pub(crate) fn run_workspace_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<WorkspaceArguments>(arguments)
        {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        WorkspaceCommand::List(list) => run_link_call(
            args.options,
            |caller_session_id| WorkspaceListArguments {
                caller_session_id,
                include_archived: list.include_archived,
                cursor: list.page.cursor(),
                limit: list.page.limit(),
            },
            |client, input| async move { client.workspace_list(input).await },
        ),
    }
}
