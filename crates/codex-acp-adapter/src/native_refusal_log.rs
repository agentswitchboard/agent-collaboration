//! Keep only correlation fields while a native callback waits for a refusal.
use serde_json::Value;

pub struct NativeRefusalLog {
    method: String,
    thread_id: String,
    turn_id: Option<String>,
    server_name: Option<String>,
    tool_name: Option<String>,
}

impl NativeRefusalLog {
    #[must_use]
    pub fn from_callback(method: &str, params: &Value) -> Self {
        let field = |name: &str| params.get(name).and_then(Value::as_str);
        let is_mcp = method == "mcpServer/elicitation/request";
        let tool_name = if is_mcp
            && params
                .pointer("/_meta/codex_approval_kind")
                .and_then(Value::as_str)
                == Some("mcp_tool_call")
        {
            params.pointer("/_meta/tool_name").and_then(Value::as_str)
        } else {
            None
        };
        Self {
            method: method.to_owned(),
            thread_id: field("threadId").unwrap_or("unknown").to_owned(),
            turn_id: field("turnId").map(str::to_owned),
            server_name: field("serverName").filter(|_| is_mcp).map(str::to_owned),
            tool_name: tool_name.map(str::to_owned),
        }
    }

    pub fn warn_before_reply(
        &self,
        request_id: &Value,
        reason: &'static str,
        interrupt_turn: bool,
    ) {
        tracing::warn!(
            thread_id = self.thread_id.as_str(),
            turn_id = self.turn_id.as_deref().unwrap_or("none"),
            method = self.method.as_str(),
            request_id = %request_id,
            reason,
            interrupt_turn,
            server_name = self.server_name.as_deref(),
            tool_name = self.tool_name.as_deref(),
            "native Codex request refused",
        );
    }
}
