//! `agent-collaboration post`: the command-line forms of the post tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    PostListArguments, PostSearchArguments, SearchQuery,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{
    PostId, PostShowArguments, WorkspaceId,
};

use collaboration_client::central_tool_port::RemovedField;
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::{ListPageArguments, PostScopeArguments};

/// The post commands this build carries; every other `post` subcommand stays retired.
pub(crate) const POST_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "show",
        removed_inputs: PostShowArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "list",
        removed_inputs: PostListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "search",
        removed_inputs: PostSearchArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration post",
    bin_name = "agent-collaboration post",
    arg_required_else_help = true
)]
struct PostArguments {
    #[command(subcommand)]
    operation: PostCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum PostCommand {
    /// Read one post from Central.
    Show(ShowArguments),
    /// List one page of posts in the workspace, an area or a thread.
    List(ListArguments),
    /// Search one page of posts in the workspace, an area or a thread for text.
    Search(SearchArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    post_id: PostId,
}

#[derive(Args)]
struct ListArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[command(flatten)]
    scope: PostScopeArguments,
    #[command(flatten)]
    page: ListPageArguments,
}

#[derive(Args)]
struct SearchArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    #[command(flatten)]
    scope: PostScopeArguments,
    /// The text the posts must contain.
    #[arg(long, value_parser = parse_search_text)]
    text: SearchQuery,
    #[command(flatten)]
    page: ListPageArguments,
}

/// Runs one post command through the collaboration API socket and returns the exit code.
pub(crate) fn run_post_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<PostArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        PostCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| PostShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                post_id: show.post_id,
            },
            |client, input| async move { client.post_show(input).await },
        ),
        PostCommand::List(list) => {
            let Some(scope) = list.scope.scope() else {
                return args
                    .options
                    .refuse_removed_input(RemovedField::ProjectPostScope);
            };
            run_link_call(
                args.options,
                |caller_session_id| PostListArguments {
                    caller_session_id,
                    workspace_id: list.workspace_id,
                    scope,
                    cursor: list.page.cursor(),
                    limit: list.page.limit(),
                },
                |client, input| async move { client.post_list(input).await },
            )
        }
        PostCommand::Search(search) => {
            let Some(scope) = search.scope.scope() else {
                return args
                    .options
                    .refuse_removed_input(RemovedField::ProjectPostScope);
            };
            run_link_call(
                args.options,
                |caller_session_id| PostSearchArguments {
                    caller_session_id,
                    workspace_id: search.workspace_id,
                    scope,
                    text: search.text,
                    cursor: search.page.cursor(),
                    limit: search.page.limit(),
                },
                |client, input| async move { client.post_search(input).await },
            )
        }
    }
}

fn parse_search_text(value: &str) -> Result<SearchQuery, String> {
    SearchQuery::try_from(value.to_owned()).map_err(|error| error.to_string())
}
