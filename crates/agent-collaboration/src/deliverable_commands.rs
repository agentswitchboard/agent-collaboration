//! `agent-collaboration deliverable`: the command-line forms of the deliverable tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::work_item_write_tools::{
    DeliverableCreateArguments, RequestId, ResourceName,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};

/// The deliverable commands this build carries.
pub(crate) const DELIVERABLE_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "create",
    removed_inputs: DeliverableCreateArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration deliverable",
    bin_name = "agent-collaboration deliverable",
    arg_required_else_help = true
)]
struct DeliverableArguments {
    #[command(subcommand)]
    operation: DeliverableCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum DeliverableCommand {
    /// Create one deliverable in a project; the project must not be closed.
    Create(CreateArguments),
}

#[derive(Args)]
struct CreateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The project the deliverable belongs to.
    #[arg(long)]
    project_id: ProjectId,
    #[arg(long, value_parser = parse_resource_name)]
    title: ResourceName,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one deliverable command through the collaboration API socket and returns the exit
/// code.
pub(crate) fn run_deliverable_command(arguments: Vec<OsString>) -> i32 {
    let args = match crate::automation_argument_feedback::parse_arguments::<DeliverableArguments>(
        arguments,
    ) {
        Ok(args) => args,
        Err(exit) => return exit,
    };
    match args.operation {
        DeliverableCommand::Create(create) => run_link_call(
            args.options,
            |caller_session_id| DeliverableCreateArguments {
                caller_session_id,
                workspace_id: create.workspace_id,
                project_id: create.project_id,
                title: create.title,
                request_id: create.request_id,
            },
            |client, input| async move { client.deliverable_create(input).await },
        ),
    }
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}
