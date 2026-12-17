//! A permission request for one of the Router's own MCP tools is answered
//! Allow Once without asking a person (D84: "we need our Router's tools
//! allowed in Antigravity").
//!
//! The runtime checks the offer and limits matching to this connection's
//! injected catalog. The provider knows how its agent encodes the server
//! and tool in the call's name, title and raw input.
//!
//! ACP cannot distinguish a third-party server using an accepted spelling
//! of the same server and tool. Calls reaching the Router still undergo the
//! Router's own validation.

use crate::mcp_http_server::RouterMcpTool;
use crate::{RouterMcpToolCallCandidate, RouterMcpToolCallKind};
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
    let kind = match fields.kind {
        Some(ToolKind::Other) => RouterMcpToolCallKind::Other,
        Some(ToolKind::Execute) => RouterMcpToolCallKind::Execute,
        _ => return None,
    };
    if !fields.locations.as_ref().is_none_or(Vec::is_empty)
        || !fields.content.as_ref().is_none_or(Vec::is_empty)
    {
        return None;
    }
    let raw_input = fields.raw_input.as_ref()?.as_object()?;
    let (name, title) = (fields.name.as_deref()?, fields.title.as_deref()?);
    let candidate = RouterMcpToolCallCandidate {
        kind,
        name,
        title,
        raw_input,
    };
    let option = single_allow_once(options)?;
    router_tools
        .iter()
        .any(|router_tool| {
            behavior.matches_router_mcp_tool_call(candidate, &router_tool.server, &router_tool.tool)
        })
        .then_some(option)
}

fn single_allow_once(options: &[PermissionOption]) -> Option<PermissionOptionId> {
    let mut allow_once = options
        .iter()
        .filter(|option| option.kind == PermissionOptionKind::AllowOnce);
    let option = allow_once.next()?.option_id.clone();
    allow_once.next().is_none().then_some(option)
}

/// Replay a permission offer through ACP decoding and the provider's actual
/// matcher without exposing SDK types to provider adapters.
#[cfg(feature = "test-support")]
pub fn router_mcp_tool_allowance_for_test(
    offer: serde_json::Value,
    catalog: &[(&str, &str)],
    behavior: &dyn crate::ProviderBehavior,
) -> serde_json::Result<Option<String>> {
    let request: agent_client_protocol::schema::v1::RequestPermissionRequest =
        serde_json::from_value(offer)?;
    let tools: Vec<_> = catalog
        .iter()
        .map(|&(server, tool)| RouterMcpTool {
            server: server.to_owned(),
            tool: tool.to_owned(),
        })
        .collect();
    Ok(
        router_mcp_tool_allowance(&request.tool_call, &request.options, &tools, behavior)
            .map(|id| id.0.to_string()),
    )
}

#[cfg(test)]
#[path = "router_mcp_tool_allowance_test.rs"]
mod tests;
