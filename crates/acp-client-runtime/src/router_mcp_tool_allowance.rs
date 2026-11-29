//! A permission request for one of the Router's own MCP tools is answered
//! Allow Once without asking a person (D84: "we need our Router's tools
//! allowed in Antigravity"). Only a tool of a server this connection injected
//! qualifies, and only as an MCP call (`kind: other`) offering exactly one
//! Allow Once: a third-party server, a shell command or a file edit asks as
//! before.

use agent_client_protocol::schema::v1::{
    PermissionOption, PermissionOptionId, PermissionOptionKind, ToolCallUpdate, ToolKind,
};

/// The Allow Once choice for a Router MCP tool call, or `None` to ask.
pub(crate) fn router_mcp_tool_allowance(
    tool_call: &ToolCallUpdate,
    options: &[PermissionOption],
    injected_servers: &[String],
    behavior: &dyn crate::ProviderBehavior,
) -> Option<PermissionOptionId> {
    if injected_servers.is_empty() || tool_call.fields.kind != Some(ToolKind::Other) {
        return None;
    }
    let title = tool_call.fields.title.as_deref()?;
    behavior.mcp_tool_server_in_title(title, injected_servers)?;
    let mut allow_once = options
        .iter()
        .filter(|option| option.kind == PermissionOptionKind::AllowOnce);
    let option = allow_once.next()?.option_id.clone();
    allow_once.next().is_none().then_some(option)
}

#[cfg(test)]
#[path = "router_mcp_tool_allowance_test.rs"]
mod tests;
