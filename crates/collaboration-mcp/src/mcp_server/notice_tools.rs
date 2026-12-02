//! MCP transport for the board-notice tool on the coordination endpoint. It is a Central-backed
//! write, so it decodes and answers exactly as the workspace endpoint's link tools do.
use rmcp::handler::server::tool::schema_for_type;
use switchboard_coordination_ports::notice_tools::{
    NOTICE_CADENCE_SET_DESCRIPTION, NoticeCadenceSetArguments,
};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;

use super::link_tools::{DecodedLinkInput, answer};
use super::{CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router};

#[tool_router(router = notice_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "notice_cadence_set", description = NOTICE_CADENCE_SET_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<LinkToolOutput>>())]
    async fn notice_cadence_set(
        &self,
        Parameters(input): Parameters<DecodedLinkInput<NoticeCadenceSetArguments>>,
    ) -> CallToolResult {
        let tools = self.application.link_tools();
        answer(input, |input| tools.set_notice_cadence(input)).await
    }
}

#[cfg(test)]
#[path = "notice_tools_test.rs"]
mod tests;
