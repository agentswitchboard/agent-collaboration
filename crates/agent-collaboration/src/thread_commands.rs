//! `agent-collaboration thread`: the command-line forms of the thread tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::protocol::workspace_list_tools::{AreaId, ThreadListArguments};
use collaboration_client::protocol::workspace_tools::{ThreadId, ThreadShowArguments, WorkspaceId};

use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The thread commands this build carries; every other `thread` subcommand stays retired.
pub(crate) const THREAD_COMMANDS: &[&str] = &["show", "list"];

#[derive(Parser)]
#[command(
    name = "agent-collaboration thread",
    bin_name = "agent-collaboration thread",
    arg_required_else_help = true
)]
struct ThreadArguments {
    #[command(subcommand)]
    operation: ThreadCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum ThreadCommand {
    /// Read one thread from Central.
    Show(ShowArguments),
    /// List one page of threads in an area, or in the whole workspace.
    List(ListArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
}

#[derive(Args)]
struct ListArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The area to list; without it, the whole workspace.
    #[arg(long)]
    area_id: Option<AreaId>,
    /// Only the threads you are a member of.
    #[arg(long)]
    followed_only: bool,
    #[command(flatten)]
    page: ListPageArguments,
}

/// Runs one thread command through the collaboration API socket and returns the exit code.
pub(crate) fn run_thread_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<ThreadArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        ThreadCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| ThreadShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                thread_id: show.thread_id,
            },
            |client, input| async move { client.thread_show(input).await },
        ),
        ThreadCommand::List(list) => run_link_call(
            args.options,
            |caller_session_id| ThreadListArguments {
                caller_session_id,
                workspace_id: list.workspace_id,
                area_id: list.area_id,
                followed_only: list.followed_only,
                cursor: list.page.cursor(),
                limit: list.page.limit(),
            },
            |client, input| async move { client.thread_list(input).await },
        ),
    }
}
