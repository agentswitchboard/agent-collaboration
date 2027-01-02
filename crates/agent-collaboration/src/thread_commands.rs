//! `agent-collaboration thread`: the command-line forms of the thread tools.
use std::ffi::OsString;

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_workspace_ports::thread_write_tools::{
    Addressee, AreaId, MemberRole, PostText, RequestId, ResourceName, ThreadCreateArguments,
    ThreadJoinArguments, ThreadLeaveArguments, ThreadPostArguments, ThreadReopenArguments,
    ThreadResolveArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    ThreadListArguments, ThreadMembersListArguments,
};
use collaboration_client::switchboard_workspace_ports::workspace_tools::{
    ThreadId, ThreadShowArguments, WorkspaceId,
};

use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolArguments;

use crate::link_command::LinkCommand;
use crate::link_command_runner::{LinkCommandOptions, run_link_call};
use crate::list_page_arguments::ListPageArguments;

/// The thread commands this build carries; every other `thread` subcommand stays retired.
pub(crate) const THREAD_COMMANDS: &[LinkCommand] = &[
    LinkCommand {
        verb: "members-list",
        removed_inputs: ThreadMembersListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "show",
        removed_inputs: ThreadShowArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "list",
        removed_inputs: ThreadListArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "reopen",
        removed_inputs: ThreadReopenArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "resolve",
        removed_inputs: ThreadResolveArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "leave",
        removed_inputs: ThreadLeaveArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "post",
        removed_inputs: ThreadPostArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "create",
        removed_inputs: ThreadCreateArguments::REMOVED_INPUTS,
    },
    LinkCommand {
        verb: "join",
        removed_inputs: ThreadJoinArguments::REMOVED_INPUTS,
    },
];

#[derive(Parser)]
#[command(
    name = "agent-collaboration thread",
    bin_name = "agent-collaboration thread",
    arg_required_else_help = true
)]
struct ThreadArguments {
    #[command(subcommand)]
    operation: ThreadCommand,
    #[command(flatten)]
    options: LinkCommandOptions,
}

#[derive(Subcommand)]
enum ThreadCommand {
    /// List thread members, optionally including former members.
    MembersList {
        #[arg(long)]
        workspace_id: WorkspaceId,
        #[arg(long)]
        thread_id: ThreadId,
        #[arg(long)]
        include_left: bool,
        #[command(flatten)]
        page: ListPageArguments,
    },
    /// Read one thread from Central.
    Show(ShowArguments),
    /// List one page of threads in an area, or in the whole workspace.
    List(ListArguments),
    /// Resolve one thread; the reason becomes its closing post.
    Resolve(ResolveArguments),
    /// Leave one thread. Leaving neither resolves nor hands it over.
    Leave(ThreadWriteArguments),
    /// Reopen a resolved thread.
    Reopen(ThreadWriteArguments),
    /// Post to one thread; the post waits in this Mac's outbox for the next minute mark.
    Post(PostArguments),
    /// Create one thread in an area, with its first post; you become a participant.
    Create(CreateArguments),
    /// Join one thread as a participant or an observer. Posting to an open thread joins it too.
    Join(JoinArguments),
}

#[derive(Args)]
struct ShowArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
}

#[derive(Args)]
struct ListArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The area to list; without it, the whole workspace.
    #[arg(long)]
    area_id: Option<AreaId>,
    /// Only the threads you are a member of.
    #[arg(long)]
    followed_only: bool,
    #[command(flatten)]
    page: ListPageArguments,
}

#[derive(Args)]
struct ResolveArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    /// Why the thread is resolved; Central writes it as the closing post.
    #[arg(long, value_parser = parse_post_text)]
    reason: PostText,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct ThreadWriteArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct PostArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    /// The post's text.
    #[arg(long, value_parser = parse_post_text)]
    body: PostText,
    /// One addressee as JSON, such as {"kind":"actor","actorIdentityId":"UUID"}; repeat for more.
    #[arg(long = "addressee", value_parser = parse_addressee)]
    addressees: Vec<Addressee>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct CreateArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    /// The area the thread belongs to; find it with `area list`.
    #[arg(long)]
    area_id: AreaId,
    #[arg(long, value_parser = parse_resource_name)]
    title: ResourceName,
    /// The thread's first post.
    #[arg(long, value_parser = parse_post_text)]
    body: PostText,
    /// One addressee of the first post as JSON; repeat for more.
    #[arg(long = "addressee", value_parser = parse_addressee)]
    addressees: Vec<Addressee>,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

#[derive(Args)]
struct JoinArguments {
    #[arg(long)]
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    /// participant (may post) or observer.
    #[arg(long, value_parser = parse_member_role, default_value = "participant")]
    role: MemberRole,
    /// Your own write ID, for a safe resend within 24 hours.
    #[arg(long)]
    request_id: Option<RequestId>,
}

/// Runs one thread command through the collaboration API socket and returns the exit code.
pub(crate) fn run_thread_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<ThreadArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    match args.operation {
        ThreadCommand::MembersList {
            workspace_id,
            thread_id,
            include_left,
            page,
        } => run_link_call(
            args.options,
            |caller_session_id| ThreadMembersListArguments {
                caller_session_id,
                workspace_id,
                thread_id,
                include_left,
                cursor: page.cursor(),
                limit: page.limit(),
            },
            |client, input| async move { client.thread_members_list(input).await },
        ),
        ThreadCommand::Show(show) => run_link_call(
            args.options,
            |caller_session_id| ThreadShowArguments {
                caller_session_id,
                workspace_id: show.workspace_id,
                thread_id: show.thread_id,
            },
            |client, input| async move { client.thread_show(input).await },
        ),
        ThreadCommand::List(list) => run_link_call(
            args.options,
            |caller_session_id| ThreadListArguments {
                caller_session_id,
                workspace_id: list.workspace_id,
                area_id: list.area_id,
                followed_only: list.followed_only,
                cursor: list.page.cursor(),
                limit: list.page.limit(),
            },
            |client, input| async move { client.thread_list(input).await },
        ),
        ThreadCommand::Resolve(resolve) => run_link_call(
            args.options,
            |caller_session_id| ThreadResolveArguments {
                caller_session_id,
                workspace_id: resolve.workspace_id,
                thread_id: resolve.thread_id,
                reason: resolve.reason,
                request_id: resolve.request_id,
            },
            |client, input| async move { client.thread_resolve(input).await },
        ),
        ThreadCommand::Reopen(reopen) => run_link_call(
            args.options,
            |caller_session_id| ThreadReopenArguments {
                caller_session_id,
                workspace_id: reopen.workspace_id,
                thread_id: reopen.thread_id,
                request_id: reopen.request_id,
            },
            |client, input| async move { client.thread_reopen(input).await },
        ),
        ThreadCommand::Leave(leave) => run_link_call(
            args.options,
            |caller_session_id| ThreadLeaveArguments {
                caller_session_id,
                workspace_id: leave.workspace_id,
                thread_id: leave.thread_id,
                request_id: leave.request_id,
            },
            |client, input| async move { client.thread_leave(input).await },
        ),
        ThreadCommand::Post(post) => run_link_call(
            args.options,
            |caller_session_id| ThreadPostArguments {
                caller_session_id,
                workspace_id: post.workspace_id,
                thread_id: post.thread_id,
                body: post.body,
                addressees: post.addressees,
                request_id: post.request_id,
            },
            |client, input| async move { client.thread_post(input).await },
        ),
        ThreadCommand::Create(create) => run_link_call(
            args.options,
            |caller_session_id| ThreadCreateArguments {
                caller_session_id,
                workspace_id: create.workspace_id,
                area_id: create.area_id,
                title: create.title,
                body: create.body,
                addressees: create.addressees,
                request_id: create.request_id,
            },
            |client, input| async move { client.thread_create(input).await },
        ),
        ThreadCommand::Join(join) => run_link_call(
            args.options,
            |caller_session_id| ThreadJoinArguments {
                caller_session_id,
                workspace_id: join.workspace_id,
                thread_id: join.thread_id,
                role: join.role,
                request_id: join.request_id,
            },
            |client, input| async move { client.thread_join(input).await },
        ),
    }
}

fn parse_post_text(value: &str) -> Result<PostText, String> {
    PostText::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_member_role(value: &str) -> Result<MemberRole, String> {
    match value {
        "participant" => Ok(MemberRole::Participant),
        "observer" => Ok(MemberRole::Observer),
        other => Err(format!(
            "{other} is not a role: use participant or observer"
        )),
    }
}

fn parse_addressee(value: &str) -> Result<Addressee, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}
