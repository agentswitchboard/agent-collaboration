//! `agent-collaboration area`: the command-line forms of the area tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::AreaListArguments;
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;
use collaboration_client::switchboard_workspace_ports::workspace_write_tools::{
    AreaArchiveArguments, AreaCreateArguments, AreaId, AreaUpdateArguments, RequestId,
    RequiredDescription, ResourceName,
};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The area commands this build carries.
pub(crate) const AREA_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "list",
        removed_inputs: AreaListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "create",
        removed_inputs: AreaCreateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "update",
        removed_inputs: AreaUpdateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "archive",
        removed_inputs: AreaArchiveArguments::REMOVED_INPUTS,
    },
];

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
    /// Create one area in a workspace.
    Create(CreateArguments),
    /// Rename one area, and replace its description when one is given.
    Update(UpdateArguments),
    /// Archive one area.
    Archive(ArchiveArguments),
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

#[derive(Args)]
struct CreateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[arg(long, value_parser = parse_resource_name)]
    name: ResourceName,
    /// Non-blank description of the area.
    #[arg(long, value_parser = parse_required_description)]
    description: RequiredDescription,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct UpdateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    area_id: AreaId,
    /// The area's name after the update.
    #[arg(long, value_parser = parse_resource_name)]
    name: ResourceName,
    /// A non-blank description that replaces the area's own; without it the description stays.
    #[arg(long, value_parser = parse_required_description)]
    description: Option<RequiredDescription>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct ArchiveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    area_id: AreaId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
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
        AreaCommand::Create(create) => run_link_call(
            args.options,
            |caller_session_id| AreaCreateArguments {
                caller_session_id,
                workspace_id: create.workspace_id,
                name: create.name,
                description: create.description,
                request_id: create.request_id,
            },
            |client, input| async move { client.area_create(input).await },
        ),
        AreaCommand::Update(update) => run_link_call(
            args.options,
            |caller_session_id| AreaUpdateArguments {
                caller_session_id,
                workspace_id: update.workspace_id,
                area_id: update.area_id,
                name: update.name,
                description: update.description,
                request_id: update.request_id,
            },
            |client, input| async move { client.area_update(input).await },
        ),
        AreaCommand::Archive(archive) => run_link_call(
            args.options,
            |caller_session_id| AreaArchiveArguments {
                caller_session_id,
                workspace_id: archive.workspace_id,
                area_id: archive.area_id,
                request_id: archive.request_id,
            },
            |client, input| async move { client.area_archive(input).await },
        ),
    }
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_required_description(value: &str) -> Result<RequiredDescription, String> {
    RequiredDescription::try_from(value.to_owned()).map_err(|error| error.to_string())
}
