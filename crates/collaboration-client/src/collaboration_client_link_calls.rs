//! The Central-backed tools of the collaboration client: each sends its arguments to the tool of
//! the same name and decodes the one typed output, whether the tool answered or refused.
use collaboration_protocol::McpEndpoint;
use serde::Serialize;
use switchboard_coordination_ports::notice_tools::NoticeCadenceSetArguments;
use switchboard_workspace_ports::inbox_tools::{InboxAcknowledgeArguments, InboxFetchArguments};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::outgoing_write_tools::RequestStatusArguments;
use switchboard_workspace_ports::thread_write_tools::{
    ThreadCreateArguments, ThreadJoinArguments, ThreadLeaveArguments, ThreadPostArguments,
    ThreadResolveArguments,
};
use switchboard_workspace_ports::work_item_write_tools::{
    DeliverableCreateArguments, IssueCreateArguments, IssueSetStatusArguments, IssueUpdateArguments,
};
use switchboard_workspace_ports::work_trail_write_tools::WorkTrailAddArguments;
use switchboard_workspace_ports::workspace_list_tools::{
    AreaListArguments, PostListArguments, PostSearchArguments, ThreadListArguments,
    WorkTrailShowArguments, WorkspaceListArguments,
};
use switchboard_workspace_ports::workspace_tools::{
    PostShowArguments, ProjectShowArguments, ThreadShowArguments,
};
use switchboard_workspace_ports::workspace_write_tools::{
    AreaArchiveArguments, AreaCreateArguments, AreaUpdateArguments, ProjectCreateArguments,
    ProjectSetStatusArguments, ProjectUpdateArguments,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};

impl CollaborationClient {
    /// Reads one thread from Central; a refusal arrives as the same typed output.
    pub async fn thread_show(
        &self,
        arguments: ThreadShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_show", &arguments).await
    }

    /// Reads one project from Central; a refusal arrives as the same typed output.
    pub async fn project_show(
        &self,
        arguments: ProjectShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_show", &arguments).await
    }

    /// Reads one post from Central; a refusal arrives as the same typed output.
    pub async fn post_show(
        &self,
        arguments: PostShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("post_show", &arguments).await
    }

    /// Lists one page of threads from Central; a refusal arrives as the same typed output.
    pub async fn thread_list(
        &self,
        arguments: ThreadListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_list", &arguments).await
    }

    /// Lists one page of posts from Central; a refusal arrives as the same typed output.
    pub async fn post_list(
        &self,
        arguments: PostListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("post_list", &arguments).await
    }

    /// Searches one page of posts in Central; a refusal arrives as the same typed output.
    pub async fn post_search(
        &self,
        arguments: PostSearchArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("post_search", &arguments).await
    }

    /// Reads one page of a project's work log from Central; a refusal arrives as the same
    /// typed output.
    pub async fn work_trail_show(
        &self,
        arguments: WorkTrailShowArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("work_trail_show", &arguments).await
    }

    /// Resolves one thread in Central; a refusal arrives as the same typed output.
    pub async fn thread_resolve(
        &self,
        arguments: ThreadResolveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_resolve", &arguments).await
    }

    /// Leaves one thread in Central; a refusal arrives as the same typed output.
    pub async fn thread_leave(
        &self,
        arguments: ThreadLeaveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_leave", &arguments).await
    }

    /// Posts to one thread through this Mac's outbox; a refusal arrives as the same typed
    /// output.
    pub async fn thread_post(
        &self,
        arguments: ThreadPostArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_post", &arguments).await
    }

    /// Creates one thread in Central at once; a refusal arrives as the same typed output.
    pub async fn thread_create(
        &self,
        arguments: ThreadCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_create", &arguments).await
    }

    /// Joins one thread in Central at once; a refusal arrives as the same typed output.
    pub async fn thread_join(
        &self,
        arguments: ThreadJoinArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("thread_join", &arguments).await
    }

    /// Adds one entry to a project's work log at once; a refusal arrives as the same typed
    /// output.
    pub async fn work_trail_add(
        &self,
        arguments: WorkTrailAddArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("work_trail_add", &arguments).await
    }

    /// Reads one page of the caller's unread board changes; a refusal arrives as the same
    /// typed output.
    pub async fn inbox_fetch(
        &self,
        arguments: InboxFetchArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("inbox_fetch", &arguments).await
    }

    /// Marks board changes read through a position; a refusal arrives as the same typed
    /// output.
    pub async fn inbox_acknowledge(
        &self,
        arguments: InboxAcknowledgeArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("inbox_acknowledge", &arguments).await
    }

    /// Lists one page of a workspace's areas; a refusal arrives as the same typed output.
    pub async fn area_list(
        &self,
        arguments: AreaListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_list", &arguments).await
    }

    /// Creates one area in Central at once; a refusal arrives as the same typed output.
    pub async fn area_create(
        &self,
        arguments: AreaCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_create", &arguments).await
    }

    /// Creates one project in Central at once; a refusal arrives as the same typed output.
    pub async fn project_create(
        &self,
        arguments: ProjectCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_create", &arguments).await
    }

    /// Renames one area, and replaces its description when one is given, in Central at once; a
    /// refusal arrives as the same typed output.
    pub async fn area_update(
        &self,
        arguments: AreaUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_update", &arguments).await
    }

    /// Archives one area in Central at once; a refusal arrives as the same typed output.
    pub async fn area_archive(
        &self,
        arguments: AreaArchiveArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("area_archive", &arguments).await
    }

    /// Retitles one project, and replaces its description when one is given, in Central at
    /// once; a refusal arrives as the same typed output.
    pub async fn project_update(
        &self,
        arguments: ProjectUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_update", &arguments).await
    }

    /// Sets one project's status in Central at once; a refusal arrives as the same typed
    /// output.
    pub async fn project_set_status(
        &self,
        arguments: ProjectSetStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("project_set_status", &arguments).await
    }

    /// Creates one deliverable in a project in Central at once; a refusal arrives as the same
    /// typed output.
    pub async fn deliverable_create(
        &self,
        arguments: DeliverableCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("deliverable_create", &arguments).await
    }

    /// Creates one issue in a deliverable in Central at once; a refusal arrives as the same
    /// typed output.
    pub async fn issue_create(
        &self,
        arguments: IssueCreateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_create", &arguments).await
    }

    /// Retitles one issue in Central at once; a refusal arrives as the same typed output.
    pub async fn issue_update(
        &self,
        arguments: IssueUpdateArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_update", &arguments).await
    }

    /// Sets one issue's status in Central at once; a refusal arrives as the same typed output.
    pub async fn issue_set_status(
        &self,
        arguments: IssueSetStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("issue_set_status", &arguments).await
    }

    /// Reads what became of one of the caller's own writes; a refusal arrives as the same
    /// typed output.
    pub async fn request_status(
        &self,
        arguments: RequestStatusArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("request_status", &arguments).await
    }

    /// Lists one page of the workspaces this Mac may serve; a refusal arrives as the same typed
    /// output.
    pub async fn workspace_list(
        &self,
        arguments: WorkspaceListArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call("workspace_list", &arguments).await
    }

    /// Sets how often Central writes board notices into the calling session, at once, on the
    /// coordination endpoint; a refusal arrives as the same typed output.
    pub async fn notice_cadence_set(
        &self,
        arguments: NoticeCadenceSetArguments,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call_on(McpEndpoint::Coordination, "notice_cadence_set", &arguments)
            .await
    }

    /// Calls one Central-backed tool on the workspace endpoint.
    async fn link_call<Args: Serialize>(
        &self,
        tool: &str,
        arguments: &Args,
    ) -> Result<LinkToolOutput, ClientError> {
        self.link_call_on(McpEndpoint::Workspace, tool, arguments)
            .await
    }

    /// Calls one Central-backed tool on the endpoint that serves it. Its tool errors carry the
    /// same typed output, so both a success and a refusal decode into it.
    async fn link_call_on<Args: Serialize>(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: &Args,
    ) -> Result<LinkToolOutput, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid Central tool arguments"))?;
        match self
            .connection
            .answer_with_timeout(endpoint, tool, arguments, DEFAULT_CALL_TIMEOUT)
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid Central tool result")),
            ToolAnswer::Failure(value) => {
                <LinkToolOutput as serde::Deserialize>::deserialize(&value)
                    .map_err(|_| rejection_from_tool_failure(value))
            }
        }
    }
}
