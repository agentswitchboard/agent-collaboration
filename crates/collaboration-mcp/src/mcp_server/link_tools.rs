//! MCP transport for the Central-backed tools: decode the input, call the link family, and
//! convert its one result. Only a success is an MCP success; every other answer is a tool
//! error carrying the same typed output and text.
use std::future::Future;

use central_tool_port::LinkRefusal;
use collaboration_service::collaboration_application::link_answers::link_tool_output;
use rmcp::{handler::server::tool::schema_for_type, model::ContentBlock, schemars};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use switchboard_workspace_ports::backlog_write_tools::{
    BACKLOG_ADD_DESCRIPTION, BACKLOG_CLOSE_DESCRIPTION, BACKLOG_REMOVE_DESCRIPTION,
    BACKLOG_UPDATE_DESCRIPTION, BacklogAddArguments, BacklogCloseArguments, BacklogRemoveArguments,
    BacklogUpdateArguments,
};
use switchboard_workspace_ports::dependency_write_tools::{
    DEPENDENCY_ADD_DESCRIPTION, DEPENDENCY_REMOVE_DESCRIPTION, DependencyAddArguments,
    DependencyRemoveArguments,
};
use switchboard_workspace_ports::inbox_tools::{
    INBOX_ACKNOWLEDGE_DESCRIPTION, INBOX_FETCH_DESCRIPTION, InboxAcknowledgeArguments,
    InboxFetchArguments,
};
use switchboard_workspace_ports::link_tool_result::{
    LinkToolArguments, LinkToolOutput, LinkToolResult,
};
use switchboard_workspace_ports::outgoing_write_tools::{
    REQUEST_STATUS_DESCRIPTION, RequestStatusArguments,
};
use switchboard_workspace_ports::reference_write_tools::{
    REFERENCE_ADD_DESCRIPTION, REFERENCE_LINK_ADD_DESCRIPTION, REFERENCE_LINK_REMOVE_DESCRIPTION,
    REFERENCE_REMOVE_DESCRIPTION, ReferenceAddArguments, ReferenceLinkAddArguments,
    ReferenceLinkRemoveArguments, ReferenceRemoveArguments,
};
use switchboard_workspace_ports::role_write_tools::{
    ROLE_DELIVERABLE_GRANT_DESCRIPTION, ROLE_DELIVERABLE_RELEASE_DESCRIPTION,
    ROLE_PROJECT_GRANT_DESCRIPTION, ROLE_PROJECT_RELEASE_DESCRIPTION,
    RoleDeliverableGrantArguments, RoleDeliverableReleaseArguments, RoleProjectGrantArguments,
    RoleProjectReleaseArguments,
};
use switchboard_workspace_ports::thread_write_tools::{
    THREAD_CREATE_DESCRIPTION, THREAD_JOIN_DESCRIPTION, THREAD_LEAVE_DESCRIPTION,
    THREAD_POST_DESCRIPTION, THREAD_RESOLVE_DESCRIPTION, ThreadCreateArguments,
    ThreadJoinArguments, ThreadLeaveArguments, ThreadPostArguments, ThreadResolveArguments,
};
use switchboard_workspace_ports::work_item_write_tools::{
    DELIVERABLE_CREATE_DESCRIPTION, DeliverableCreateArguments, ISSUE_CREATE_DESCRIPTION,
    ISSUE_SET_STATUS_DESCRIPTION, ISSUE_UPDATE_DESCRIPTION, IssueCreateArguments,
    IssueSetStatusArguments, IssueUpdateArguments,
};
use switchboard_workspace_ports::work_trail_write_tools::{
    PROPOSE_OWNER_DECISION_DESCRIPTION, ProposeOwnerDecisionArguments, WORK_TRAIL_ADD_DESCRIPTION,
    WorkTrailAddArguments,
};
use switchboard_workspace_ports::workspace_list_tools::{
    AREA_LIST_DESCRIPTION, AreaListArguments, POST_LIST_DESCRIPTION, POST_SEARCH_DESCRIPTION,
    PROJECT_LIST_DESCRIPTION, PostListArguments, PostSearchArguments, ProjectListArguments,
    THREAD_LIST_DESCRIPTION, ThreadListArguments, WORK_TRAIL_SHOW_DESCRIPTION,
    WORKSPACE_LIST_DESCRIPTION, WorkTrailShowArguments, WorkspaceListArguments,
};
use switchboard_workspace_ports::workspace_tools::{
    POST_SHOW_DESCRIPTION, PROJECT_SHOW_DESCRIPTION, PostShowArguments, ProjectShowArguments,
    THREAD_SHOW_DESCRIPTION, ThreadShowArguments,
};
use switchboard_workspace_ports::workspace_write_tools::{
    AREA_ARCHIVE_DESCRIPTION, AREA_CREATE_DESCRIPTION, AREA_UPDATE_DESCRIPTION,
    AreaArchiveArguments, AreaCreateArguments, AreaUpdateArguments, PROJECT_CREATE_DESCRIPTION,
    PROJECT_SET_STATUS_DESCRIPTION, PROJECT_UPDATE_DESCRIPTION, ProjectCreateArguments,
    ProjectSetStatusArguments, ProjectUpdateArguments,
};

use super::{
    CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router,
    validation_failure,
};

#[tool_router(router = link_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "thread_show", description = THREAD_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_show(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadShowArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.show_thread(input)).await
    }

    #[tool(name = "project_show", description = PROJECT_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn project_show(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProjectShowArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.show_project(input)).await
    }

    #[tool(name = "post_show", description = POST_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn post_show(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<PostShowArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.show_post(input)).await
    }

    #[tool(name = "thread_list", description = THREAD_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_threads(input)).await
    }

    #[tool(name = "post_list", description = POST_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn post_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<PostListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_posts(input)).await
    }

    #[tool(name = "post_search", description = POST_SEARCH_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn post_search(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<PostSearchArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.search_posts(input)).await
    }

    #[tool(name = "work_trail_show", description = WORK_TRAIL_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn work_trail_show(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<WorkTrailShowArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.show_work_trail(input)).await
    }

    #[tool(name = "thread_resolve", description = THREAD_RESOLVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_resolve(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadResolveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.resolve_thread(input)).await
    }

    #[tool(name = "thread_leave", description = THREAD_LEAVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_leave(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadLeaveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.leave_thread(input)).await
    }

    #[tool(name = "workspace_list", description = WORKSPACE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn workspace_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<WorkspaceListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_workspaces(input)).await
    }

    #[tool(name = "thread_post", description = THREAD_POST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_post(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadPostArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.post_to_thread(input)).await
    }

    #[tool(name = "thread_create", description = THREAD_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_create(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadCreateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.create_thread(input)).await
    }

    #[tool(name = "thread_join", description = THREAD_JOIN_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_join(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadJoinArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.join_thread(input)).await
    }

    #[tool(name = "work_trail_add", description = WORK_TRAIL_ADD_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn work_trail_add(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<WorkTrailAddArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.add_work_trail_entry(input)).await
    }

    #[tool(name = "work_trail_propose_owner_decision", description = PROPOSE_OWNER_DECISION_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn work_trail_propose_owner_decision(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProposeOwnerDecisionArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.propose_owner_decision(input)).await
    }

    #[tool(name = "inbox_fetch", description = INBOX_FETCH_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn inbox_fetch(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InboxFetchArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.fetch_inbox(input)).await
    }

    #[tool(name = "inbox_acknowledge", description = INBOX_ACKNOWLEDGE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn inbox_acknowledge(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InboxAcknowledgeArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.acknowledge_inbox(input)).await
    }

    #[tool(name = "area_list", description = AREA_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn area_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<AreaListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_areas(input)).await
    }

    #[tool(name = "project_list", description = PROJECT_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn project_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProjectListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_projects(input)).await
    }

    #[tool(name = "area_create", description = AREA_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn area_create(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<AreaCreateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.create_area(input)).await
    }

    #[tool(name = "project_create", description = PROJECT_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn project_create(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProjectCreateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.create_project(input)).await
    }

    #[tool(name = "area_update", description = AREA_UPDATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn area_update(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<AreaUpdateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.update_area(input)).await
    }

    #[tool(name = "area_archive", description = AREA_ARCHIVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn area_archive(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<AreaArchiveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.archive_area(input)).await
    }

    #[tool(name = "project_update", description = PROJECT_UPDATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn project_update(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProjectUpdateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.update_project(input)).await
    }

    #[tool(name = "project_set_status", description = PROJECT_SET_STATUS_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn project_set_status(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProjectSetStatusArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.set_project_status(input)).await
    }

    #[tool(name = "deliverable_create", description = DELIVERABLE_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn deliverable_create(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<DeliverableCreateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.create_deliverable(input)).await
    }

    #[tool(name = "issue_create", description = ISSUE_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn issue_create(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<IssueCreateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.create_issue(input)).await
    }

    #[tool(name = "issue_update", description = ISSUE_UPDATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn issue_update(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<IssueUpdateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.update_issue(input)).await
    }

    #[tool(name = "issue_set_status", description = ISSUE_SET_STATUS_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn issue_set_status(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<IssueSetStatusArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.set_issue_status(input)).await
    }

    #[tool(name = "request_status", description = REQUEST_STATUS_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn request_status(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<RequestStatusArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.request_status(input)).await
    }

    #[tool(name = "role_project_grant", description = ROLE_PROJECT_GRANT_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn role_project_grant(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<RoleProjectGrantArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.grant_project_role(input)).await
    }

    #[tool(name = "role_project_release", description = ROLE_PROJECT_RELEASE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn role_project_release(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<RoleProjectReleaseArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.release_project_role(input)).await
    }

    #[tool(name = "role_deliverable_grant", description = ROLE_DELIVERABLE_GRANT_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn role_deliverable_grant(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<RoleDeliverableGrantArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.grant_deliverable_role(input)).await
    }

    #[tool(name = "role_deliverable_release", description = ROLE_DELIVERABLE_RELEASE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn role_deliverable_release(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<RoleDeliverableReleaseArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.release_deliverable_role(input)).await
    }

    #[tool(name = "dependency_add", description = DEPENDENCY_ADD_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn dependency_add(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<DependencyAddArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.add_dependency(input)).await
    }

    #[tool(name = "dependency_remove", description = DEPENDENCY_REMOVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn dependency_remove(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<DependencyRemoveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.remove_dependency(input)).await
    }

    #[tool(name = "backlog_add", description = BACKLOG_ADD_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn backlog_add(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<BacklogAddArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.add_backlog_item(input)).await
    }

    #[tool(name = "backlog_update", description = BACKLOG_UPDATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn backlog_update(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<BacklogUpdateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.update_backlog_item(input)).await
    }

    #[tool(name = "backlog_remove", description = BACKLOG_REMOVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn backlog_remove(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<BacklogRemoveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.remove_backlog_item(input)).await
    }

    #[tool(name = "backlog_close", description = BACKLOG_CLOSE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn backlog_close(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<BacklogCloseArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.close_backlog_item(input)).await
    }

    #[tool(name = "reference_add", description = REFERENCE_ADD_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn reference_add(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ReferenceAddArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.add_reference(input)).await
    }

    #[tool(name = "reference_remove", description = REFERENCE_REMOVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn reference_remove(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ReferenceRemoveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.remove_reference(input)).await
    }

    #[tool(name = "reference_link_add", description = REFERENCE_LINK_ADD_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn reference_link_add(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ReferenceLinkAddArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.add_reference_link(input)).await
    }

    #[tool(name = "reference_link_remove", description = REFERENCE_LINK_REMOVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn reference_link_remove(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ReferenceLinkRemoveArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.remove_reference_link(input)).await
    }
}

/// Runs the tool on decoded input, or words the decoding refusal, then converts the answer.
pub(super) async fn answer<Arguments, Call, Answer>(
    input: DecodedLinkInput<Arguments>,
    call: Call,
) -> CallToolResult
where
    Call: FnOnce(Arguments) -> Answer,
    Answer: Future<Output = LinkToolOutput>,
{
    let output = match input.0 {
        Ok(input) => call(input).await,
        Err(code) => link_tool_output(LinkToolResult::Refused { code }),
    };
    link_tool_call_result(&output)
}
/// The one converter every Central-backed tool's answer goes through.
fn link_tool_call_result(output: &LinkToolOutput) -> CallToolResult {
    let Ok(structured) = serde_json::to_value(output) else {
        return validation_failure("Could not encode the tool's answer. Check the Router.");
    };
    let mut result = if output.result.succeeded() {
        CallToolResult::structured(structured)
    } else {
        CallToolResult::structured_error(structured)
    };
    result.content = vec![ContentBlock::text(output.text.clone())];
    result
}

/// Advertises the arguments' exact schema, and refuses an old input by name instead of as an
/// unknown field.
pub(super) struct DecodedLinkInput<Arguments>(Result<Arguments, LinkRefusal>);

impl<Arguments: LinkToolArguments> schemars::JsonSchema for DecodedLinkInput<Arguments> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Arguments::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Arguments::json_schema(generator)
    }
}

impl<'de, Arguments: LinkToolArguments> Deserialize<'de> for DecodedLinkInput<Arguments> {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        let value = Value::deserialize(decoder)?;
        Ok(Self(Arguments::deserialize(&value).map_err(|_| {
            Arguments::removed_input(&value).map_or(LinkRefusal::InvalidArguments, |field| {
                LinkRefusal::RemovedInput { field }
            })
        })))
    }
}

#[cfg(test)]
#[path = "link_tools_board_test.rs"]
mod board_tests;
#[cfg(test)]
#[path = "link_tools_board_writes_test.rs"]
mod board_write_tests;
#[cfg(test)]
#[path = "link_tools_list_test.rs"]
mod list_tests;
#[cfg(test)]
#[path = "link_tools_outgoing_test.rs"]
mod outgoing_tests;
#[cfg(test)]
#[path = "link_tools_relation_writes_test.rs"]
mod relation_write_tests;
#[cfg(test)]
#[path = "link_tools_show_test.rs"]
mod show_tests;
#[cfg(test)]
#[path = "link_tools_test_fixture.rs"]
pub(super) mod test_fixture;
#[cfg(test)]
#[path = "link_tools_test.rs"]
mod tests;
#[cfg(test)]
#[path = "link_tools_work_trail_test.rs"]
mod work_trail_tests;
#[cfg(test)]
#[path = "link_tools_workspace_test.rs"]
mod workspace_tests;
#[cfg(test)]
#[path = "link_tools_write_test.rs"]
mod write_tests;
