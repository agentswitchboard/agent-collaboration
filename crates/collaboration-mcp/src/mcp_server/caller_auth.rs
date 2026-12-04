//! Hop 1 MCP caller extraction and `callerSessionId` anti-spoof enforcement.

use collaboration_contracts::McpAuthenticatedCaller;
use collaboration_protocol::McpEndpoint;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value};

use super::structured_tool_error;

/// Extracts the Hop 1 authenticated caller injected by the HTTP auth middleware.
pub(super) fn authenticated_caller(
    context: &rmcp::service::RequestContext<rmcp::service::RoleServer>,
) -> McpAuthenticatedCaller {
    context
        .extensions
        .get::<http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<McpAuthenticatedCaller>())
        .cloned()
        .unwrap_or(McpAuthenticatedCaller::Unproven)
}

/// Enforces caller binding on coordination and workspace tools when a verified Hop 1
/// session bearer token is present:
/// - If `callerSessionId` is supplied and differs from the bound session -> hard refuse.
/// - If `callerSessionId` is omitted or null -> bind it directly to the authenticated session.
pub(super) fn enforce_bound_caller_session_id(
    endpoint: McpEndpoint,
    caller: &McpAuthenticatedCaller,
    arguments: &mut Option<Map<String, Value>>,
) -> Result<(), Box<CallToolResult>> {
    if !matches!(endpoint, McpEndpoint::Coordination | McpEndpoint::Workspace) {
        return Ok(());
    }
    let McpAuthenticatedCaller::Session(bound) = caller else {
        return Ok(());
    };
    let bound_session_id = String::from(bound.session_id.clone());
    let map = arguments.get_or_insert_with(Map::new);
    match map.get("callerSessionId") {
        Some(Value::String(supplied)) if supplied == &bound_session_id => Ok(()),
        Some(Value::Null) | None => {
            map.insert(
                "callerSessionId".to_owned(),
                Value::String(bound_session_id),
            );
            Ok(())
        }
        Some(_) => Err(Box::new(caller_mismatch_error())),
    }
}

fn caller_mismatch_error() -> CallToolResult {
    structured_tool_error(serde_json::json!({
        "kind": "callerMismatch",
        "stage": "authentication",
        "effect": "none",
        "message": "callerSessionId does not match the authenticated Hop 1 MCP session",
    }))
}
