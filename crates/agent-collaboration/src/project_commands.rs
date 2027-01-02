//! `agent-collaboration project`: the command-line forms of the project tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::ProjectListArguments;
use collaboration_client::switchboard_workspace_ports::workspace_tools::{
    ProjectId, ProjectShowArguments, WorkspaceId,
};
use collaboration_client::switchboard_workspace_ports::workspace_write_tools::{
    ActorRef, AreaId, ProjectCreateArguments, ProjectSetStatusArguments, ProjectUpdateArguments,
    RequestId, RequiredDescription, ResourceName, WorkStatus,
};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;
use crate::work_status_argument::parse_work_status;

/// The project commands this build carries; every other `project` subcommand stays retired.
pub(crate) const PROJECT_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "show",
        removed_inputs: ProjectShowArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "list",
        removed_inputs: ProjectListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "create",
        removed_inputs: ProjectCreateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "update",
        removed_inputs: ProjectUpdateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "set-status",
        removed_inputs: ProjectSetStatusArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration project",
    bin_name = "agent-collaboration project",
    arg_required_else_help = true
)]
struct ProjectArguments {
    #[command(subcommand)]
    operation: ProjectCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum ProjectCommand {
    /// Read one project from Central.
    Show(ShowArguments),
    /// List one page of an area's projects.
    List(ListArguments),
    /// Create one project in an area of a workspace.
    Create(CreateArguments),
    /// Retitle one project, and replace its description when one is given.
    Update(UpdateArguments),
    /// Set one project's status.
    SetStatus(SetStatusArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
}

#[derive(Args)]
struct ListArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The area whose projects to list; find it with `area list`.
    #[arg(long)]
    area_id: AreaId,
    #[command(flatten)]
    page: ListPageArguments,
}

#[derive(Args)]
struct CreateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The area the project belongs to; find it with `area list`.
    #[arg(long)]
    area_id: AreaId,
    #[arg(long, value_parser = parse_resource_name)]
    title: ResourceName,
    /// Non-blank description of the project.
    #[arg(long, value_parser = parse_required_description)]
    description: RequiredDescription,
    /// Project lead as JSON (for example {"kind":"me"}); defaults to the calling session.
    #[arg(long, value_parser = parse_actor_ref)]
    lead: Option<ActorRef>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct UpdateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
    /// The project's title after the update.
    #[arg(long, value_parser = parse_resource_name)]
    title: ResourceName,
    /// A non-blank description that replaces the project's own; without it the description
    /// stays.
    #[arg(long, value_parser = parse_required_description)]
    description: Option<RequiredDescription>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct SetStatusArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
    /// backlog, open, on-hold or closed; closing needs every deliverable closed first.
    #[arg(long, value_parser = parse_work_status)]
    status: WorkStatus,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one project command through the collaboration API socket and returns the exit code.
pub(crate) fn run_project_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<ProjectArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        ProjectCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| ProjectShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                project_id: show.project_id,
            },
            |client, input| async move { client.project_show(input).await },
        ),
        ProjectCommand::List(list) => run_link_call(
            args.options,
            |caller_session_id| ProjectListArguments {
                caller_session_id,
                workspace_id: list.workspace_id,
                area_id: list.area_id,
                cursor: list.page.cursor(),
                limit: list.page.limit(),
            },
            |client, input| async move { client.project_list(input).await },
        ),
        ProjectCommand::Create(create) => run_link_call(
            args.options,
            |caller_session_id| ProjectCreateArguments {
                caller_session_id,
                workspace_id: create.workspace_id,
                area_id: create.area_id,
                title: create.title,
                description: create.description,
                lead: create.lead,
                request_id: create.request_id,
            },
            |client, input| async move { client.project_create(input).await },
        ),
        ProjectCommand::Update(update) => run_link_call(
            args.options,
            |caller_session_id| ProjectUpdateArguments {
                caller_session_id,
                workspace_id: update.workspace_id,
                project_id: update.project_id,
                title: update.title,
                description: update.description,
                request_id: update.request_id,
            },
            |client, input| async move { client.project_update(input).await },
        ),
        ProjectCommand::SetStatus(set) => run_link_call(
            args.options,
            |caller_session_id| ProjectSetStatusArguments {
                caller_session_id,
                workspace_id: set.workspace_id,
                project_id: set.project_id,
                status: set.status,
                request_id: set.request_id,
            },
            |client, input| async move { client.project_set_status(input).await },
        ),
    }
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_required_description(value: &str) -> Result<RequiredDescription, String> {
    RequiredDescription::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_actor_ref(value: &str) -> Result<ActorRef, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}
