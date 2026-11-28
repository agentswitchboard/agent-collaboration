//! `agent-collaboration post`: the command-line forms of the post tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::protocol::workspace_tools::{PostId, PostShowArguments, WorkspaceId};

use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The post commands this build carries; every other `post` subcommand stays retired.
pub(crate) const POST_COMMANDS: &[&str] = &["show"];

#[derive(Parser)]
#[command(
    name = "agent-collaboration post",
    bin_name = "agent-collaboration post",
    arg_required_else_help = true
)]
struct PostArguments {
    #[command(subcommand)]
    operation: PostCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum PostCommand {
    /// Read one post from Central.
    Show(ShowArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    post_id: PostId,
}

/// Runs one post command through the collaboration API socket and returns the exit code.
pub(crate) fn run_post_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<PostArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        PostCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| PostShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                post_id: show.post_id,
            },
            |client, input| async move { client.post_show(input).await },
        ),
    }
}
