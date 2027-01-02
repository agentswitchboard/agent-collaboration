//! `agent-collaboration role`: the command-line forms of the project and deliverable role tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;
use collaboration_client::switchboard_workspace_ports::role_write_tools::{
    ActorRef, DeliverableId, DeliverableRole, ProjectRole, RequestId,
    RoleDeliverableGrantArguments, RoleDeliverableReleaseArguments, RoleProjectGrantArguments,
    RoleProjectReleaseArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::{ListPageArguments, WorkItemScopeArguments};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::RoleListArguments;

/// The role commands this build carries; every other `role` subcommand stays retired.
pub(crate) const ROLE_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "list",
        removed_inputs: RoleListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "project-grant",
        removed_inputs: RoleProjectGrantArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "project-release",
        removed_inputs: RoleProjectReleaseArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "deliverable-grant",
        removed_inputs: RoleDeliverableGrantArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "deliverable-release",
        removed_inputs: RoleDeliverableReleaseArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration role",
    bin_name = "agent-collaboration role",
    arg_required_else_help = true
)]
struct RoleArguments {
    #[command(subcommand)]
    operation: RoleCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum RoleCommand {
    /// List project or deliverable role holders.
    List {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[command(flatten)]
        scope: WorkItemScopeArguments,
        #[arg(long)]
        include_ended: bool,
        #[command(flatten)]
        page: ListPageArguments,
    },
    /// Grant a project role (lead or advisor).
    ProjectGrant(ProjectGrantArguments),
    /// Release a project role (lead or advisor; Central refuses releasing lead).
    ProjectRelease(ProjectReleaseArguments),
    /// Grant a deliverable role (implementer, verifier or reviewer).
    DeliverableGrant(DeliverableGrantArguments),
    /// Release a deliverable role (implementer, verifier or reviewer).
    DeliverableRelease(DeliverableReleaseArguments),
}

#[derive(Args)]
struct ProjectGrantArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[arg(long)]
    project_id: ProjectId,
    /// Project role: lead or advisor.
    #[arg(long, value_parser = parse_project_role)]
    role: ProjectRole,
    /// Role holder as JSON (for example {"kind":"me"}).
    #[arg(long, value_parser = parse_actor_ref)]
    holder: ActorRef,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct ProjectReleaseArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[arg(long)]
    project_id: ProjectId,
    /// Project role: lead or advisor.
    #[arg(long, value_parser = parse_project_role)]
    role: ProjectRole,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct DeliverableGrantArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[arg(long)]
    deliverable_id: DeliverableId,
    /// Deliverable role: implementer, verifier or reviewer.
    #[arg(long, value_parser = parse_deliverable_role)]
    role: DeliverableRole,
    /// Role holder as JSON (for example {"kind":"me"}).
    #[arg(long, value_parser = parse_actor_ref)]
    holder: ActorRef,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct DeliverableReleaseArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[arg(long)]
    deliverable_id: DeliverableId,
    /// Deliverable role: implementer, verifier or reviewer.
    #[arg(long, value_parser = parse_deliverable_role)]
    role: DeliverableRole,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one role command through the collaboration API socket and returns the exit code.
pub(crate) fn run_role_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<RoleArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        RoleCommand::List {
            workspace_id,
            scope,
            include_ended,
            page,
        } => {
            let Some(scope) = scope.scope() else {
                return 2;
            };
            run_link_call(
                args.options,
                |caller_session_id| RoleListArguments {
                    caller_session_id,
                    workspace_id,
                    scope,
                    include_ended,
                    cursor: page.cursor(),
                    limit: page.limit(),
                },
                |client, input| async move { client.role_list(input).await },
            )
        }
        RoleCommand::ProjectGrant(grant) => run_link_call(
            args.options,
            |caller_session_id| RoleProjectGrantArguments {
                caller_session_id,
                workspace_id: grant.workspace_id,
                project_id: grant.project_id,
                role: grant.role,
                holder: grant.holder,
                request_id: grant.request_id,
            },
            |client, input| async move { client.role_project_grant(input).await },
        ),
        RoleCommand::ProjectRelease(release) => run_link_call(
            args.options,
            |caller_session_id| RoleProjectReleaseArguments {
                caller_session_id,
                workspace_id: release.workspace_id,
                project_id: release.project_id,
                role: release.role,
                request_id: release.request_id,
            },
            |client, input| async move { client.role_project_release(input).await },
        ),
        RoleCommand::DeliverableGrant(grant) => run_link_call(
            args.options,
            |caller_session_id| RoleDeliverableGrantArguments {
                caller_session_id,
                workspace_id: grant.workspace_id,
                deliverable_id: grant.deliverable_id,
                role: grant.role,
                holder: grant.holder,
                request_id: grant.request_id,
            },
            |client, input| async move { client.role_deliverable_grant(input).await },
        ),
        RoleCommand::DeliverableRelease(release) => run_link_call(
            args.options,
            |caller_session_id| RoleDeliverableReleaseArguments {
                caller_session_id,
                workspace_id: release.workspace_id,
                deliverable_id: release.deliverable_id,
                role: release.role,
                request_id: release.request_id,
            },
            |client, input| async move { client.role_deliverable_release(input).await },
        ),
    }
}

fn parse_project_role(value: &str) -> Result<ProjectRole, String> {
    match value {
        "lead" => Ok(ProjectRole::Lead),
        "advisor" => Ok(ProjectRole::Advisor),
        other => Err(format!(
            "{other} is not a project role: use lead or advisor"
        )),
    }
}

fn parse_deliverable_role(value: &str) -> Result<DeliverableRole, String> {
    match value {
        "implementer" => Ok(DeliverableRole::Implementer),
        "verifier" => Ok(DeliverableRole::Verifier),
        "reviewer" => Ok(DeliverableRole::Reviewer),
        other => Err(format!(
            "{other} is not a deliverable role: use implementer, verifier or reviewer"
        )),
    }
}

fn parse_actor_ref(value: &str) -> Result<ActorRef, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}
