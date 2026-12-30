//! Immediate writes for deliverable state, thread reopening and initiative management.
use super::link_tools::{DecodedLinkInput, answer};
use super::{CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router};
use rmcp::handler::server::tool::schema_for_type;
use switchboard_workspace_ports::initiative_write_tools::{
    INITIATIVE_CREATE_DESCRIPTION, INITIATIVE_SET_PROJECTS_DESCRIPTION,
    INITIATIVE_SET_STATUS_DESCRIPTION, INITIATIVE_UPDATE_DESCRIPTION, InitiativeCreateArguments,
    InitiativeSetProjectsArguments, InitiativeSetStatusArguments, InitiativeUpdateArguments,
};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::thread_write_tools::{
    THREAD_REOPEN_DESCRIPTION, ThreadReopenArguments,
};
use switchboard_workspace_ports::work_item_write_tools::{
    DELIVERABLE_SET_STATUS_DESCRIPTION, DELIVERABLE_UPDATE_DESCRIPTION,
    DeliverableSetStatusArguments, DeliverableUpdateArguments,
};

#[tool_router(router = board_write_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "deliverable_update", description = DELIVERABLE_UPDATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn deliverable_update(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<DeliverableUpdateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.update_deliverable(input)).await
    }

    #[tool(name = "deliverable_set_status", description = DELIVERABLE_SET_STATUS_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn deliverable_set_status(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<DeliverableSetStatusArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.set_deliverable_status(input)).await
    }

    #[tool(name = "thread_reopen", description = THREAD_REOPEN_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_reopen(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadReopenArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.reopen_thread(input)).await
    }

    #[tool(name = "initiative_create", description = INITIATIVE_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn initiative_create(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InitiativeCreateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.create_initiative(input)).await
    }

    #[tool(name = "initiative_update", description = INITIATIVE_UPDATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn initiative_update(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InitiativeUpdateArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.update_initiative(input)).await
    }

    #[tool(name = "initiative_set_status", description = INITIATIVE_SET_STATUS_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn initiative_set_status(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InitiativeSetStatusArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.set_initiative_status(input)).await
    }

    #[tool(name = "initiative_set_projects", description = INITIATIVE_SET_PROJECTS_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn initiative_set_projects(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InitiativeSetProjectsArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.set_initiative_projects(input)).await
    }
}
