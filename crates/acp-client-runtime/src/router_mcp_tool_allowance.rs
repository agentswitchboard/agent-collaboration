//! A permission request for one of the Router's own MCP tools is answered
//! Allow Once without asking a person (D84: "we need our Router's tools
//! allowed in Antigravity").
//!
//! ACP's `session/request_permission` names the tool call but carries no MCP
//! server identity of its own: an agent folds the server it was configured
//! with into the call's `name` and `title` (Antigravity: `mcp_<server>_<tool>`
//! and `Run mcp_<server>_<tool>`). So the request qualifies only when:
//!
//! - its `name` and `title` are exactly what the agent gives one tool of the
//!   closed catalog of the Router's servers this connection injected, taken
//!   from the tools each of those endpoints serves; any other name, suffix or
//!   server-name prefix asks;
//! - it has the shape of an MCP call: `kind: other`, no file `locations`, no
//!   `content`, and `rawInput` a JSON object of arguments (agy always sends one);
//! - it offers exactly one Allow Once choice.
//!
//! What remains: an MCP server the agent was configured with by someone else,
//! under exactly the name of a Router server and serving a tool of exactly a
//! Router tool's name, would be named the same; the request cannot tell them
//! apart. Every call still runs against the Router's own validation when it
//! reaches the Router.

use crate::mcp_http_server::RouterMcpTool;
use agent_client_protocol::schema::v1::{
    PermissionOption, PermissionOptionId, PermissionOptionKind, ToolCallUpdate, ToolKind,
};

/// The Allow Once choice for a Router MCP tool call, or `None` to ask.
pub(crate) fn router_mcp_tool_allowance(
    tool_call: &ToolCallUpdate,
    options: &[PermissionOption],
    router_tools: &[RouterMcpTool],
    behavior: &dyn crate::ProviderBehavior,
) -> Option<PermissionOptionId> {
    let fields = &tool_call.fields;
    let has_mcp_call_shape = fields.kind == Some(ToolKind::Other)
        && fields.locations.as_ref().is_none_or(Vec::is_empty)
        && fields.content.as_ref().is_none_or(Vec::is_empty)
        && fields
            .raw_input
            .as_ref()
            .is_some_and(serde_json::Value::is_object);
    if !has_mcp_call_shape {
        return None;
    }
    let (name, title) = (fields.name.as_deref()?, fields.title.as_deref()?);
    let names_a_router_tool = router_tools.iter().any(|router_tool| {
        behavior
            .mcp_tool_call_identity(&router_tool.server, &router_tool.tool)
            .is_some_and(|identity| identity.name == name && identity.title == title)
    });
    if !names_a_router_tool {
        return None;
    }
    let mut allow_once = options
        .iter()
        .filter(|option| option.kind == PermissionOptionKind::AllowOnce);
    let option = allow_once.next()?.option_id.clone();
    allow_once.next().is_none().then_some(option)
}

#[cfg(test)]
#[path = "router_mcp_tool_allowance_test.rs"]
mod tests;
