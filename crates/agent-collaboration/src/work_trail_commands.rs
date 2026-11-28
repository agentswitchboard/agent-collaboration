//! `agent-collaboration work-trail`: the command-line form of the work log tool.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::protocol::workspace_list_tools::{TrailTag, WorkTrailShowArguments};
use collaboration_client::protocol::workspace_tools::{ProjectId, WorkspaceId};

use collaboration_client::protocol::link_tool_result::LinkToolArguments;

use crate::link_command_groups::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The work-trail commands this build carries; every other `work-trail` subcommand stays
/// retired.
pub(crate) const WORK_TRAIL_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "show",
    removed_inputs: WorkTrailShowArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration work-trail",
    bin_name = "agent-collaboration work-trail",
    arg_required_else_help = true
)]
struct WorkTrailArguments {
    #[command(subcommand)]
    operation: WorkTrailCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum WorkTrailCommand {
    /// Read one page of a project's work log from Central.
    Show(ShowArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
    /// Only entries that carry this tag; repeat for entries that carry every listed tag.
    /// `--tag decision` is the decision view.
    #[arg(long = "tag", value_parser = parse_tag)]
    tags: Vec<TrailTag>,
    #[command(flatten)]
    page: ListPageArguments,
}

/// Runs one work-trail command through the collaboration API socket and returns the exit
/// code.
pub(crate) fn run_work_trail_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<WorkTrailArguments>(arguments)
        {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        WorkTrailCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| WorkTrailShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                project_id: show.project_id,
                tags: show.tags,
                cursor: show.page.cursor(),
                limit: show.page.limit(),
            },
            |client, input| async move { client.work_trail_show(input).await },
        ),
    }
}

fn parse_tag(value: &str) -> Result<TrailTag, String> {
    TrailTag::try_from(value.to_owned()).map_err(|error| error.to_string())
}
