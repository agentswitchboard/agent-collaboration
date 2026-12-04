//! `agent-collaboration work-trail`: the command-line forms of the work log tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::work_trail_write_tools::{
    DeliverableId, OwnerDecisionDraft, ProposeOwnerDecisionArguments, RequestId, TrailText,
    WorkLogCategory, WorkLogEntryId, WorkTrailAddArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    TrailTag, WorkTrailShowArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{ProjectId, WorkspaceId};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The work-trail commands this build carries; every other `work-trail` subcommand stays
/// retired.
pub(crate) const WORK_TRAIL_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "show",
        removed_inputs: WorkTrailShowArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "add",
        removed_inputs: WorkTrailAddArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "propose-owner-decision",
        removed_inputs: ProposeOwnerDecisionArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration work-trail",
    bin_name = "agent-collaboration work-trail",
    arg_required_else_help = true
)]
struct WorkTrailArguments {
    #[command(subcommand)]
    operation: WorkTrailCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum WorkTrailCommand {
    /// Read one page of a project's work log from Central.
    Show(ShowArguments),
    /// Add one entry to a project's work log; it applies at once and is never edited.
    Add(AddArguments),
    /// Give a signed-in person one immutable owner-decision proposal to review.
    ProposeOwnerDecision(OwnerDecisionArguments),
}

#[derive(Args)]
struct AddArguments {
    #[command(flatten)]
    entry: OwnerDecisionArguments,
    /// decision-agent (a decision you made), log, or decision-owner (a signed-in person only).
    #[arg(long, value_parser = parse_category)]
    category: WorkLogCategory,
}

#[derive(Args)]
struct OwnerDecisionArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
    #[arg(long, value_parser = parse_trail_text)]
    body: TrailText,
    /// A tag for the entry; repeat for more.
    #[arg(long = "tag", value_parser = parse_tag)]
    tags: Vec<TrailTag>,
    /// An earlier entry of the same project that this one supersedes.
    #[arg(long)]
    supersedes: Option<WorkLogEntryId>,
    /// A deliverable of the same project this entry is about.
    #[arg(long)]
    deliverable_id: Option<DeliverableId>,
    /// Reuse your own write ID to retry the same content.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    project_id: ProjectId,
    /// Only entries that carry this tag; repeat for entries that carry every listed tag.
    /// `--tag decision` is the decision view.
    #[arg(long = "tag", value_parser = parse_tag)]
    tags: Vec<TrailTag>,
    #[command(flatten)]
    page: ListPageArguments,
}

/// Runs one work-trail command through the collaboration API socket and returns the exit
/// code.
pub(crate) fn run_work_trail_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<WorkTrailArguments>(arguments)
        {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        WorkTrailCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| WorkTrailShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                project_id: show.project_id,
                tags: show.tags,
                cursor: show.page.cursor(),
                limit: show.page.limit(),
            },
            |client, input| async move { client.work_trail_show(input).await },
        ),
        WorkTrailCommand::Add(add) => run_link_call(
            args.options,
            |caller_session_id| WorkTrailAddArguments {
                caller_session_id,
                workspace_id: add.entry.workspace_id,
                project_id: add.entry.project_id,
                body: add.entry.body,
                category: add.category,
                tags: add.entry.tags,
                supersedes: add.entry.supersedes,
                deliverable_id: add.entry.deliverable_id,
                request_id: add.entry.request_id,
            },
            |client, input| async move { client.work_trail_add(input).await },
        ),
        WorkTrailCommand::ProposeOwnerDecision(entry) => run_link_call(
            args.options,
            |caller_session_id| ProposeOwnerDecisionArguments {
                caller_session_id,
                workspace_id: entry.workspace_id,
                request_id: entry.request_id,
                draft: OwnerDecisionDraft {
                    project_id: entry.project_id,
                    body: entry.body,
                    tags: entry.tags,
                    supersedes: entry.supersedes,
                    deliverable_id: entry.deliverable_id,
                },
            },
            |client, input| async move { client.work_trail_propose_owner_decision(input).await },
        ),
    }
}

fn parse_category(value: &str) -> Result<WorkLogCategory, String> {
    match value {
        "decision-agent" => Ok(WorkLogCategory::DecisionAgent),
        "decision-owner" => Ok(WorkLogCategory::DecisionOwner),
        "log" => Ok(WorkLogCategory::Log),
        other => Err(format!(
            "{other} is not a category: use decision-agent, decision-owner or log"
        )),
    }
}

fn parse_trail_text(value: &str) -> Result<TrailText, String> {
    TrailText::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_tag(value: &str) -> Result<TrailTag, String> {
    TrailTag::try_from(value.to_owned()).map_err(|error| error.to_string())
}
