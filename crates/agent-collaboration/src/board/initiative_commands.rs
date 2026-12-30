//! Command-line forms of the initiative tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::initiative_write_tools::{
    InitiativeCreateArguments, InitiativeSetProjectsArguments, InitiativeSetStatusArguments,
    InitiativeUpdateArguments,
};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    InitiativeId, InitiativeListArguments, InitiativeShowArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};
use collaboration_client::switchboard_workspace_ports::workspace_write_tools::{
    Description, RequestId, ResourceName, WorkStatus,
};

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;
use crate::work_status_argument::parse_work_status;

pub(crate) const INITIATIVE_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "list",
        removed_inputs: InitiativeListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "show",
        removed_inputs: InitiativeShowArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "create",
        removed_inputs: InitiativeCreateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "update",
        removed_inputs: InitiativeUpdateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "set-status",
        removed_inputs: InitiativeSetStatusArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "set-projects",
        removed_inputs: InitiativeSetProjectsArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration initiative",
    bin_name = "agent-collaboration initiative",
    arg_required_else_help = true
)]
struct InitiativeArguments {
    #[command(subcommand)]
    operation: InitiativeCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum InitiativeCommand {
    /// List a page of initiatives in the workspace.
    List {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[command(flatten)]
        page: ListPageArguments,
    },
    /// Show one initiative with its ordered projects.
    Show {
        #[arg(long)]
        workspace_id: WorkspaceId,
        initiative_id: InitiativeId,
    },
    /// Create an initiative.
    Create {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[command(flatten)]
        details: InitiativeDetails,
        #[arg(long)]
        request_id: Option<RequestId>,
    },
    /// Replace an initiative's name and description.
    Update {
        #[command(flatten)]
        target: InitiativeWrite,
        #[command(flatten)]
        details: InitiativeDetails,
    },
    /// Set an initiative's status.
    SetStatus {
        #[command(flatten)]
        target: InitiativeWrite,
        /// backlog, open, on-hold or closed.
        #[arg(long, value_parser = parse_work_status)]
        status: WorkStatus,
    },
    /// Replace the complete list of projects in order.
    SetProjects {
        #[command(flatten)]
        target: InitiativeWrite,
        /// JSON array of distinct project IDs in this workspace. Use [] to clear the list.
        #[arg(long, value_parser = parse_project_ids)]
        project_ids: OrderedProjectIds,
    },
}

#[derive(Args)]
struct InitiativeWrite {
    #[arg(long)]
    workspace_id: WorkspaceId,
    initiative_id: InitiativeId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct InitiativeDetails {
    #[arg(long, value_parser = parse_resource_name)]
    name: ResourceName,
    #[arg(long, value_parser = parse_description)]
    description: Description,
}

#[derive(Clone)]
struct OrderedProjectIds(Vec<ProjectId>);

fn parse_project_ids(value: &str) -> Result<OrderedProjectIds, String> {
    serde_json::from_str(value)
        .map(OrderedProjectIds)
        .map_err(|error| error.to_string())
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_description(value: &str) -> Result<Description, String> {
    Description::try_from(value.to_owned()).map_err(|error| error.to_string())
}

pub(crate) fn run_initiative_command(arguments: Vec<OsString>) -> i32 {
    let args = match crate::automation_argument_feedback::parse_arguments::<InitiativeArguments>(
        arguments,
    ) {
        Ok(args) => args,
        Err(exit) => return exit,
    };
    match args.operation {
        InitiativeCommand::List { workspace_id, page } => run_link_call(
            args.options,
            |caller_session_id| InitiativeListArguments {
                caller_session_id,
                workspace_id,
                cursor: page.cursor(),
                limit: page.limit(),
            },
            |client, input| async move { client.initiative_list(input).await },
        ),
        InitiativeCommand::Show {
            workspace_id,
            initiative_id,
        } => run_link_call(
            args.options,
            |caller_session_id| InitiativeShowArguments {
                caller_session_id,
                workspace_id,
                initiative_id,
            },
            |client, input| async move { client.initiative_show(input).await },
        ),
        InitiativeCommand::Create {
            workspace_id,
            details,
            request_id,
        } => run_link_call(
            args.options,
            |caller_session_id| InitiativeCreateArguments {
                caller_session_id,
                workspace_id,
                name: details.name,
                description: details.description,
                request_id,
            },
            |client, input| async move { client.initiative_create(input).await },
        ),
        InitiativeCommand::Update { target, details } => run_link_call(
            args.options,
            |caller_session_id| InitiativeUpdateArguments {
                caller_session_id,
                workspace_id: target.workspace_id,
                initiative_id: target.initiative_id,
                name: details.name,
                description: details.description,
                request_id: target.request_id,
            },
            |client, input| async move { client.initiative_update(input).await },
        ),
        InitiativeCommand::SetStatus { target, status } => run_link_call(
            args.options,
            |caller_session_id| InitiativeSetStatusArguments {
                caller_session_id,
                workspace_id: target.workspace_id,
                initiative_id: target.initiative_id,
                status,
                request_id: target.request_id,
            },
            |client, input| async move { client.initiative_set_status(input).await },
        ),
        InitiativeCommand::SetProjects {
            target,
            project_ids,
        } => run_link_call(
            args.options,
            |caller_session_id| InitiativeSetProjectsArguments {
                caller_session_id,
                workspace_id: target.workspace_id,
                initiative_id: target.initiative_id,
                project_ids: project_ids.0,
                request_id: target.request_id,
            },
            |client, input| async move { client.initiative_set_projects(input).await },
        ),
    }
}
