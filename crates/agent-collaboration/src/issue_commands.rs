//! `agent-collaboration issue`: the command-line forms of the issue tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::work_item_write_tools::{
    DeliverableId, IssueCreateArguments, IssueId, IssueSetStatusArguments, IssueTitle,
    IssueUpdateArguments, RequestId, WorkStatus,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::{ListPageArguments, WorkItemScopeArguments};
use crate::work_status_argument::parse_work_status;
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::IssueListArguments;

/// The issue commands this build carries.
pub(crate) const ISSUE_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "list",
        removed_inputs: IssueListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "create",
        removed_inputs: IssueCreateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "update",
        removed_inputs: IssueUpdateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "set-status",
        removed_inputs: IssueSetStatusArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration issue",
    bin_name = "agent-collaboration issue",
    arg_required_else_help = true
)]
struct IssueArguments {
    #[command(subcommand)]
    operation: IssueCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum IssueCommand {
    /// List issues for one deliverable or a whole project.
    List {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[command(flatten)]
        scope: WorkItemScopeArguments,
        #[command(flatten)]
        page: ListPageArguments,
    },
    /// Create one issue in a deliverable; it starts in backlog.
    Create(CreateArguments),
    /// Retitle one issue.
    Update(UpdateArguments),
    /// Set one issue's status.
    SetStatus(SetStatusArguments),
}

#[derive(Args)]
struct CreateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The deliverable the issue belongs to.
    #[arg(long)]
    deliverable_id: DeliverableId,
    #[arg(long, value_parser = parse_issue_title)]
    title: IssueTitle,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct UpdateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    issue_id: IssueId,
    /// The issue's title after the update.
    #[arg(long, value_parser = parse_issue_title)]
    title: IssueTitle,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct SetStatusArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    issue_id: IssueId,
    /// backlog, open, on-hold or closed; in a closed project only closed.
    #[arg(long, value_parser = parse_work_status)]
    status: WorkStatus,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one issue command through the collaboration API socket and returns the exit code.
pub(crate) fn run_issue_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<IssueArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        IssueCommand::List {
            workspace_id,
            scope,
            page,
        } => {
            let Some(scope) = scope.scope() else {
                return 2;
            };
            run_link_call(
                args.options,
                |caller_session_id| IssueListArguments {
                    caller_session_id,
                    workspace_id,
                    scope,
                    cursor: page.cursor(),
                    limit: page.limit(),
                },
                |client, input| async move { client.issue_list(input).await },
            )
        }
        IssueCommand::Create(create) => run_link_call(
            args.options,
            |caller_session_id| IssueCreateArguments {
                caller_session_id,
                workspace_id: create.workspace_id,
                deliverable_id: create.deliverable_id,
                title: create.title,
                request_id: create.request_id,
            },
            |client, input| async move { client.issue_create(input).await },
        ),
        IssueCommand::Update(update) => run_link_call(
            args.options,
            |caller_session_id| IssueUpdateArguments {
                caller_session_id,
                workspace_id: update.workspace_id,
                issue_id: update.issue_id,
                title: update.title,
                request_id: update.request_id,
            },
            |client, input| async move { client.issue_update(input).await },
        ),
        IssueCommand::SetStatus(set) => run_link_call(
            args.options,
            |caller_session_id| IssueSetStatusArguments {
                caller_session_id,
                workspace_id: set.workspace_id,
                issue_id: set.issue_id,
                status: set.status,
                request_id: set.request_id,
            },
            |client, input| async move { client.issue_set_status(input).await },
        ),
    }
}

fn parse_issue_title(value: &str) -> Result<IssueTitle, String> {
    IssueTitle::try_from(value.to_owned()).map_err(|error| error.to_string())
}
