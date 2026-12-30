//! The workspace and board tool contracts: each Central-backed tool's arguments, the inputs it
//! refuses as removed, and the one result every such tool returns, shared by the MCP server,
//! the CLI and the collaboration application.
pub mod backlog_write_tools;
pub mod dependency_write_tools;
pub mod inbox_tools;
#[path = "board/initiative_write_tools.rs"]
pub mod initiative_write_tools;
pub mod link_tool_result;
pub mod outgoing_write_tools;
pub mod reference_write_tools;
pub mod role_write_tools;
pub mod thread_write_tools;
pub mod work_item_write_tools;
pub mod work_trail_write_tools;
pub mod workspace_list_tools;
pub mod workspace_tools;
pub mod workspace_write_tools;
