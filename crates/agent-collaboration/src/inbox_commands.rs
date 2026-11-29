//! `agent-collaboration inbox`: the command-line forms of the board inbox tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::inbox_tools::{
    ChangePosition, InboxAcknowledgeArguments, InboxFetchArguments, PageLimit, ReadScope, RequestId,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{ThreadId, WorkspaceId};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The inbox commands this build carries.
pub(crate) const INBOX_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "fetch",
        removed_inputs: InboxFetchArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "acknowledge",
        removed_inputs: InboxAcknowledgeArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration inbox",
    bin_name = "agent-collaboration inbox",
    arg_required_else_help = true
)]
struct InboxArguments {
    #[command(subcommand)]
    operation: InboxCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum InboxCommand {
    /// Read one page of your unread board changes in a workspace.
    Fetch(FetchArguments),
    /// Mark your board changes read through a change, for the inbox or one thread.
    Acknowledge(AcknowledgeArguments),
}

#[derive(Args)]
struct FetchArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// Continue after this change position.
    #[arg(long, value_parser = parse_position)]
    after: Option<ChangePosition>,
    #[arg(long, value_parser = parse_limit)]
    limit: PageLimit,
    /// One followed thread's unread changes; every followed thread's without it.
    #[arg(long)]
    thread_id: Option<ThreadId>,
}

#[derive(Args)]
struct AcknowledgeArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// One thread to mark; the whole inbox without it.
    #[arg(long)]
    thread_id: Option<ThreadId>,
    /// Changes through this position read as read; later ones stay unread.
    #[arg(long, value_parser = parse_position)]
    through: ChangePosition,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one inbox command through the collaboration API socket and returns the exit code.
pub(crate) fn run_inbox_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<InboxArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        InboxCommand::Fetch(fetch) => run_link_call(
            args.options,
            |caller_session_id| InboxFetchArguments {
                caller_session_id,
                workspace_id: fetch.workspace_id,
                after: fetch.after,
                limit: fetch.limit,
                thread_id: fetch.thread_id,
            },
            |client, input| async move { client.inbox_fetch(input).await },
        ),
        InboxCommand::Acknowledge(acknowledge) => run_link_call(
            args.options,
            |caller_session_id| InboxAcknowledgeArguments {
                caller_session_id,
                workspace_id: acknowledge.workspace_id,
                scope: acknowledge.thread_id.map_or(ReadScope::Inbox, |thread_id| {
                    ReadScope::Thread { thread_id }
                }),
                through: acknowledge.through,
                request_id: acknowledge.request_id,
            },
            |client, input| async move { client.inbox_acknowledge(input).await },
        ),
    }
}

fn parse_position(value: &str) -> Result<ChangePosition, String> {
    let position = value
        .parse::<u64>()
        .map_err(|_| format!("{value} is not a change position"))?;
    ChangePosition::try_from(position).map_err(|error| error.to_string())
}

fn parse_limit(value: &str) -> Result<PageLimit, String> {
    let limit = value
        .parse::<u16>()
        .map_err(|_| format!("{value} is not a page limit"))?;
    PageLimit::try_from(limit).map_err(|error| error.to_string())
}
