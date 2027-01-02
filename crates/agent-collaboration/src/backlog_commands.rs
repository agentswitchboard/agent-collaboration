//! `agent-collaboration backlog`: the command-line forms of the area backlog tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::backlog_write_tools::{
    AreaId, BacklogAddArguments, BacklogCloseArguments, BacklogItemId, BacklogRemoveArguments,
    BacklogUpdateArguments, ReferenceTarget, RequestId, RequiredDescription, ResourceName,
};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::BacklogListArguments;

/// The backlog commands this build carries.
pub(crate) const BACKLOG_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "list",
        removed_inputs: BacklogListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "add",
        removed_inputs: BacklogAddArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "update",
        removed_inputs: BacklogUpdateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "remove",
        removed_inputs: BacklogRemoveArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "close",
        removed_inputs: BacklogCloseArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration backlog",
    bin_name = "agent-collaboration backlog",
    arg_required_else_help = true
)]
struct BacklogArguments {
    #[command(subcommand)]
    operation: BacklogCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum BacklogCommand {
    /// List backlog items in an area.
    List {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[arg(long)]
        area_id: AreaId,
        #[command(flatten)]
        page: ListPageArguments,
    },
    /// Add one open backlog item to an area.
    Add(AddArguments),
    /// Update one open backlog item's title and description.
    Update(UpdateArguments),
    /// Remove one backlog item along with its references and links.
    Remove(RemoveArguments),
    /// Close one open backlog item with a note and optional closing reference link.
    Close(CloseArguments),
}

#[derive(Args)]
struct AddArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The area the backlog item belongs to.
    #[arg(long)]
    area_id: AreaId,
    #[arg(long, value_parser = parse_resource_name)]
    title: ResourceName,
    /// Non-blank description of the backlog item.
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
    item_id: BacklogItemId,
    /// The backlog item's title after the update.
    #[arg(long, value_parser = parse_resource_name)]
    title: ResourceName,
    /// Non-blank description after the update.
    #[arg(long, value_parser = parse_required_description)]
    description: RequiredDescription,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct RemoveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    item_id: BacklogItemId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct CloseArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    item_id: BacklogItemId,
    /// Non-blank note explaining why the backlog item is closed.
    #[arg(long, value_parser = parse_required_description)]
    note: RequiredDescription,
    /// Optional target item as JSON (for example {"kind":"project","id":"UUID"}).
    #[arg(long, value_parser = parse_reference_target)]
    link: Option<ReferenceTarget>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one backlog command through the collaboration API socket and returns the exit code.
pub(crate) fn run_backlog_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<BacklogArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        BacklogCommand::List {
            workspace_id,
            area_id,
            page,
        } => run_link_call(
            args.options,
            |caller_session_id| BacklogListArguments {
                caller_session_id,
                workspace_id,
                area_id,
                cursor: page.cursor(),
                limit: page.limit(),
            },
            |client, input| async move { client.backlog_list(input).await },
        ),
        BacklogCommand::Add(add) => run_link_call(
            args.options,
            |caller_session_id| BacklogAddArguments {
                caller_session_id,
                workspace_id: add.workspace_id,
                area_id: add.area_id,
                title: add.title,
                description: add.description,
                request_id: add.request_id,
            },
            |client, input| async move { client.backlog_add(input).await },
        ),
        BacklogCommand::Update(update) => run_link_call(
            args.options,
            |caller_session_id| BacklogUpdateArguments {
                caller_session_id,
                workspace_id: update.workspace_id,
                item_id: update.item_id,
                title: update.title,
                description: update.description,
                request_id: update.request_id,
            },
            |client, input| async move { client.backlog_update(input).await },
        ),
        BacklogCommand::Remove(remove) => run_link_call(
            args.options,
            |caller_session_id| BacklogRemoveArguments {
                caller_session_id,
                workspace_id: remove.workspace_id,
                item_id: remove.item_id,
                request_id: remove.request_id,
            },
            |client, input| async move { client.backlog_remove(input).await },
        ),
        BacklogCommand::Close(close) => run_link_call(
            args.options,
            |caller_session_id| BacklogCloseArguments {
                caller_session_id,
                workspace_id: close.workspace_id,
                item_id: close.item_id,
                note: close.note,
                link: close.link,
                request_id: close.request_id,
            },
            |client, input| async move { client.backlog_close(input).await },
        ),
    }
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_required_description(value: &str) -> Result<RequiredDescription, String> {
    RequiredDescription::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_reference_target(value: &str) -> Result<ReferenceTarget, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}
