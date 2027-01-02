//! Paged workspace reads and initiative detail over MCP.
use super::link_tools::{DecodedLinkInput, answer};
use super::{CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router};
use rmcp::handler::server::tool::schema_for_type;
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::workspace_list_tools::{
    BACKLOG_LIST_DESCRIPTION, BOARD_SEARCH_DESCRIPTION, BacklogListArguments, BoardSearchArguments,
    DELIVERABLE_LIST_DESCRIPTION, DeliverableListArguments, INITIATIVE_LIST_DESCRIPTION,
    INITIATIVE_SHOW_DESCRIPTION, ISSUE_LIST_DESCRIPTION, InitiativeListArguments,
    InitiativeShowArguments, IssueListArguments, PROJECT_LIST_DESCRIPTION, ProjectListArguments,
    REFERENCE_LIST_DESCRIPTION, ROLE_LIST_DESCRIPTION, ReferenceListArguments, RoleListArguments,
    THREAD_MEMBERS_LIST_DESCRIPTION, ThreadMembersListArguments,
};

#[tool_router(router = board_read_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "project_list", description = PROJECT_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn project_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ProjectListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_projects(input)).await
    }

    #[tool(name = "deliverable_list", description = DELIVERABLE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn deliverable_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<DeliverableListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_deliverables(input)).await
    }

    #[tool(name = "issue_list", description = ISSUE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn issue_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<IssueListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_issues(input)).await
    }

    #[tool(name = "role_list", description = ROLE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn role_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<RoleListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_roles(input)).await
    }

    #[tool(name = "backlog_list", description = BACKLOG_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn backlog_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<BacklogListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_backlog(input)).await
    }

    #[tool(name = "thread_members_list", description = THREAD_MEMBERS_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn thread_members_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ThreadMembersListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_thread_members(input)).await
    }

    #[tool(name = "reference_list", description = REFERENCE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn reference_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<ReferenceListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_references(input)).await
    }

    #[tool(name = "board_search", description = BOARD_SEARCH_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn board_search(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<BoardSearchArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.search_board(input)).await
    }

    #[tool(name = "initiative_list", description = INITIATIVE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn initiative_list(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InitiativeListArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.list_initiatives(input)).await
    }

    #[tool(name = "initiative_show", description = INITIATIVE_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn initiative_show(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<InitiativeShowArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.show_initiative(input)).await
    }
}
