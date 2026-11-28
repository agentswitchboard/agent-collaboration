//! `agent-collaboration thread`: the command-line forms of the thread tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::protocol::thread_write_tools::{
    PostText, RequestId, ThreadLeaveArguments, ThreadResolveArguments,
};
use collaboration_client::protocol::workspace_list_tools::{AreaId, ThreadListArguments};
use collaboration_client::protocol::workspace_tools::{ThreadId, ThreadShowArguments, WorkspaceId};

use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The thread commands this build carries; every other `thread` subcommand stays retired.
pub(crate) const THREAD_COMMANDS: &[&str] = &["show", "list", "resolve", "leave"];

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
    /// Resolve one thread; the reason becomes its closing post.
    Resolve(ResolveArguments),
    /// Leave one thread. Leaving neither resolves nor hands it over.
    Leave(LeaveArguments),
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

#[derive(Args)]
struct ResolveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    /// Why the thread is resolved; Central writes it as the closing post.
    #[arg(long, value_parser = parse_post_text)]
    reason: PostText,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct LeaveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
    /// Kept only to refuse it by name: leaving hands the thread to no one.
    #[arg(long, hide = true)]
    to: Option<String>,
    /// Kept only to refuse it by name: resolve with `thread resolve` first.
    #[arg(long, hide = true)]
    resolve: bool,
}

/// The `--to` and `--resolve` refusal: leaving neither resolves nor hands over the thread.
const LEAVE_EXTRAS_REMOVED: &str = "--to and --resolve are no longer accepted: leaving neither resolves nor hands over the thread. To resolve it, run thread resolve first, then thread leave with only the thread.";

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
        ThreadCommand::Resolve(resolve) => run_link_call(
            args.options,
            |caller_session_id| ThreadResolveArguments {
                caller_session_id,
                workspace_id: resolve.workspace_id,
                thread_id: resolve.thread_id,
                reason: resolve.reason,
                request_id: resolve.request_id,
            },
            |client, input| async move { client.thread_resolve(input).await },
        ),
        ThreadCommand::Leave(leave) => {
            if leave.to.is_some() || leave.resolve {
                return args.options.refuse_removed_input(LEAVE_EXTRAS_REMOVED);
            }
            run_link_call(
                args.options,
                |caller_session_id| ThreadLeaveArguments {
                    caller_session_id,
                    workspace_id: leave.workspace_id,
                    thread_id: leave.thread_id,
                    request_id: leave.request_id,
                },
                |client, input| async move { client.thread_leave(input).await },
            )
        }
    }
}

fn parse_post_text(value: &str) -> Result<PostText, String> {
    PostText::try_from(value.to_owned()).map_err(|error| error.to_string())
}
