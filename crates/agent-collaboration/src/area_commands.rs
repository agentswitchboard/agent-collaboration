//! `agent-collaboration area`: the command-line form of the area list tool.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::AreaListArguments;
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The area commands this build carries.
pub(crate) const AREA_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "list",
    removed_inputs: AreaListArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration area",
    bin_name = "agent-collaboration area",
    arg_required_else_help = true
)]
struct AreaArguments {
    #[command(subcommand)]
    operation: AreaCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum AreaCommand {
    /// List one page of a workspace's areas.
    List(ListArguments),
}

#[derive(Args)]
struct ListArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// Also list archived areas.
    #[arg(long)]
    include_archived: bool,
    #[command(flatten)]
    page: ListPageArguments,
}

/// Runs one area command through the collaboration API socket and returns the exit code.
pub(crate) fn run_area_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<AreaArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        AreaCommand::List(list) => run_link_call(
            args.options,
            |caller_session_id| AreaListArguments {
                caller_session_id,
                workspace_id: list.workspace_id,
                include_archived: list.include_archived,
                cursor: list.page.cursor(),
                limit: list.page.limit(),
            },
            |client, input| async move { client.area_list(input).await },
        ),
    }
}
