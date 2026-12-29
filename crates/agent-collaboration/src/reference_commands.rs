//! `agent-collaboration reference`: the command-line forms of the item reference and link tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;
use collaboration_client::switchboard_workspace_ports::reference_write_tools::{
    LinkId, ReferenceAddArguments, ReferenceId, ReferenceLinkAddArguments,
    ReferenceLinkRemoveArguments, ReferenceRemoveArguments, ReferenceSource, ReferenceTarget,
    RequestId,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    ItemRef, ReferenceDirection, ReferenceListArguments,
};

/// The reference commands this build carries.
pub(crate) const REFERENCE_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "list",
        removed_inputs: ReferenceListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "add",
        removed_inputs: ReferenceAddArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "remove",
        removed_inputs: ReferenceRemoveArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "link-add",
        removed_inputs: ReferenceLinkAddArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "link-remove",
        removed_inputs: ReferenceLinkRemoveArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration reference",
    bin_name = "agent-collaboration reference",
    arg_required_else_help = true
)]
struct ReferenceArguments {
    #[command(subcommand)]
    operation: ReferenceCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum ReferenceCommand {
    /// List incoming or outgoing references or external links for an item.
    List {
        #[arg(long)]
        workspace_id: WorkspaceId,
        /// Board item as JSON, for example {"kind":"deliverable","id":"UUID"}.
        #[arg(long, value_parser = parse_item)]
        item: ItemRef,
        /// Incoming references (to), outgoing references (from), or external links (links).
        #[arg(long, value_parser = parse_direction)]
        direction: ReferenceDirection,
        #[command(flatten)]
        page: ListPageArguments,
    },
    /// Add one typed item reference within a workspace.
    Add(AddArguments),
    /// Remove one item reference.
    Remove(RemoveArguments),
    /// Attach one external URL link to a source item.
    LinkAdd(LinkAddArguments),
    /// Remove one external URL link.
    LinkRemove(LinkRemoveArguments),
}

#[derive(Args)]
struct AddArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// Source item as JSON (for example {"kind":"deliverable","id":"UUID"}).
    #[arg(long, value_parser = parse_reference_source)]
    source: ReferenceSource,
    /// Target item as JSON (for example {"kind":"project","id":"UUID"}).
    #[arg(long, value_parser = parse_reference_target)]
    target: ReferenceTarget,
    /// Optional structured JSON details stored on the reference.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_json_value)]
    details: Option<serde_json::Value>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct RemoveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    reference_id: ReferenceId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct LinkAddArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// Source item as JSON (for example {"kind":"deliverable","id":"UUID"}).
    #[arg(long, value_parser = parse_reference_source)]
    source: ReferenceSource,
    /// External URL to attach.
    #[arg(long)]
    url: String,
    /// Human-readable title for the external link.
    #[arg(long)]
    title: String,
    /// Optional structured JSON details stored on the link.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_json_value)]
    details: Option<serde_json::Value>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct LinkRemoveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    link_id: LinkId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one reference command through the collaboration API socket and returns the exit code.
pub(crate) fn run_reference_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<ReferenceArguments>(arguments)
        {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        ReferenceCommand::List {
            workspace_id,
            item,
            direction,
            page,
        } => run_link_call(
            args.options,
            |caller_session_id| ReferenceListArguments {
                caller_session_id,
                workspace_id,
                item,
                direction,
                cursor: page.cursor(),
                limit: page.limit(),
            },
            |client, input| async move { client.reference_list(input).await },
        ),
        ReferenceCommand::Add(add) => run_link_call(
            args.options,
            |caller_session_id| ReferenceAddArguments {
                caller_session_id,
                workspace_id: add.workspace_id,
                source: add.source,
                target: add.target,
                details: add.details,
                request_id: add.request_id,
            },
            |client, input| async move { client.reference_add(input).await },
        ),
        ReferenceCommand::Remove(remove) => run_link_call(
            args.options,
            |caller_session_id| ReferenceRemoveArguments {
                caller_session_id,
                workspace_id: remove.workspace_id,
                reference_id: remove.reference_id,
                request_id: remove.request_id,
            },
            |client, input| async move { client.reference_remove(input).await },
        ),
        ReferenceCommand::LinkAdd(add) => run_link_call(
            args.options,
            |caller_session_id| ReferenceLinkAddArguments {
                caller_session_id,
                workspace_id: add.workspace_id,
                source: add.source,
                url: add.url,
                title: add.title,
                details: add.details,
                request_id: add.request_id,
            },
            |client, input| async move { client.reference_link_add(input).await },
        ),
        ReferenceCommand::LinkRemove(remove) => run_link_call(
            args.options,
            |caller_session_id| ReferenceLinkRemoveArguments {
                caller_session_id,
                workspace_id: remove.workspace_id,
                link_id: remove.link_id,
                request_id: remove.request_id,
            },
            |client, input| async move { client.reference_link_remove(input).await },
        ),
    }
}

fn parse_reference_source(value: &str) -> Result<ReferenceSource, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}

fn parse_reference_target(value: &str) -> Result<ReferenceTarget, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}

fn parse_json_value(value: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}

fn parse_item(value: &str) -> Result<ItemRef, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}

fn parse_direction(value: &str) -> Result<ReferenceDirection, String> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|error| error.to_string())
}
