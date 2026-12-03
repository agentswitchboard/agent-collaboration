//! `agent-collaboration dependency`: the command-line forms of the deliverable dependency tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::dependency_write_tools::{
    DeliverableId, DependencyAddArguments, DependencyId, DependencyRemoveArguments, RequestId,
};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The dependency commands this build carries.
pub(crate) const DEPENDENCY_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "add",
        removed_inputs: DependencyAddArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "remove",
        removed_inputs: DependencyRemoveArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration dependency",
    bin_name = "agent-collaboration dependency",
    arg_required_else_help = true
)]
struct DependencyArguments {
    #[command(subcommand)]
    operation: DependencyCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum DependencyCommand {
    /// Add one dependency edge so blocking blocks blocked within the same project.
    Add(AddArguments),
    /// Remove one deliverable dependency edge.
    Remove(RemoveArguments),
}

#[derive(Args)]
struct AddArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The prerequisite deliverable that blocks the other.
    #[arg(long)]
    blocking: DeliverableId,
    /// The deliverable waiting on blocking.
    #[arg(long)]
    blocked: DeliverableId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct RemoveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    dependency_id: DependencyId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one dependency command through the collaboration API socket and returns the exit code.
pub(crate) fn run_dependency_command(arguments: Vec<OsString>) -> i32 {
    let args = match crate::automation_argument_feedback::parse_arguments::<DependencyArguments>(
        arguments,
    ) {
        Ok(args) => args,
        Err(exit) => return exit,
    };
    match args.operation {
        DependencyCommand::Add(add) => run_link_call(
            args.options,
            |caller_session_id| DependencyAddArguments {
                caller_session_id,
                workspace_id: add.workspace_id,
                blocking: add.blocking,
                blocked: add.blocked,
                request_id: add.request_id,
            },
            |client, input| async move { client.dependency_add(input).await },
        ),
        DependencyCommand::Remove(remove) => run_link_call(
            args.options,
            |caller_session_id| DependencyRemoveArguments {
                caller_session_id,
                workspace_id: remove.workspace_id,
                dependency_id: remove.dependency_id,
                request_id: remove.request_id,
            },
            |client, input| async move { client.dependency_remove(input).await },
        ),
    }
}
