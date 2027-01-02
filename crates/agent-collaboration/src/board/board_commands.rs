//! Search areas, initiatives and projects in one workspace.
use std::ffi::OsString;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;
use clap::{Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    BoardSearchArguments, SearchQuery, SearchableKind,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::WorkspaceId;

pub(crate) const BOARD_COMMANDS: &[LinkCommand] = &[LinkCommand {
    verb: "search",
    removed_inputs: BoardSearchArguments::REMOVED_INPUTS,
}];

#[derive(Parser)]
#[command(
    name = "agent-collaboration board",
    bin_name = "agent-collaboration board",
    arg_required_else_help = true
)]
struct BoardArguments {
    #[command(subcommand)]
    operation: BoardCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum BoardCommand {
    /// Search workspace areas, initiatives and projects by text.
    Search {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[arg(long, value_parser = parse_search_text)]
        text: SearchQuery,
        /// Limit results to area, initiative, project or all.
        #[arg(long, value_parser = parse_item_kind, default_value = "all")]
        item_kind: SearchableKind,
        #[arg(long)]
        include_archived: bool,
        #[command(flatten)]
        page: ListPageArguments,
    },
}

fn parse_search_text(value: &str) -> Result<SearchQuery, String> {
    SearchQuery::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_item_kind(value: &str) -> Result<SearchableKind, String> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|error| error.to_string())
}

pub(crate) fn run_board_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<BoardArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    let BoardCommand::Search {
        workspace_id,
        text,
        item_kind,
        include_archived,
        page,
    } = args.operation;
    run_link_call(
        args.options,
        |caller_session_id| BoardSearchArguments {
            caller_session_id,
            workspace_id,
            text,
            item_kind,
            include_archived,
            cursor: page.cursor(),
            limit: page.limit(),
        },
        |client, input| async move { client.board_search(input).await },
    )
}
