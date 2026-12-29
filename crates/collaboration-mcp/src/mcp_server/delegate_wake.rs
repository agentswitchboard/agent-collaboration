//! Optional guidance belongs to the MCP text receipt. The operation stays replayable unchanged.
use collaboration_protocol::{EndpointId, RequestedSessionKind, SessionRef};
use rmcp::model::{CallToolResult, ContentBlock};
pub fn delegate_wake_reminder(parent_endpoint: &EndpointId) -> Option<String> {
    let message = match String::from(parent_endpoint.clone()).as_str() {
        "claude-local" => concat!(
            "Reminder: your Claude prompt cache lasts about 5 minutes (1 hour with extended cache). ",
            "Set a wake or keep-warm if waiting longer for this delegate."
        ),
        "codex-local" => concat!(
            "Reminder: your Codex prompt cache lasts about 5–10 minutes. ",
            "Set a wake if waiting longer for this delegate."
        ),
        "antigravity-local" => concat!(
            "Reminder: your Antigravity prompt cache lasts about 5 minutes. ",
            "Set a wake if waiting longer for this delegate."
        ),
        "cursor-local" => concat!(
            "Reminder: your Cursor prompt cache is short-lived. ",
            "Set a wake if waiting longer for this delegate."
        ),
        _ => return None,
    };
    Some(message.to_owned())
}

pub(super) fn create_reminder(
    parent: Option<&SessionRef>,
    kind: Option<RequestedSessionKind>,
) -> Option<String> {
    if kind.unwrap_or_default() != RequestedSessionKind::Delegate {
        return None;
    }
    delegate_wake_reminder(&parent?.endpoint.endpoint_id)
}
pub(super) fn with_reminder(
    mut result: CallToolResult,
    reminder: Option<String>,
) -> CallToolResult {
    let Some(message) = reminder else {
        return result;
    };
    let Some(receipt) = result.structured_content.as_ref() else {
        return result;
    };
    let accepted = match receipt.get("kind").and_then(serde_json::Value::as_str) {
        // A pending create does not yet name a delegate. A pending prompt does.
        Some("pending") => receipt.get("target").is_some(),
        Some(
            "created" | "prompt" | "completed" | "queued" | "running" | "remoteCompleted"
            | "remotePending" | "remoteSteered",
        ) => true,
        _ => false,
    };
    if accepted && result.is_error != Some(true) {
        result.content.push(ContentBlock::text(
            serde_json::json!({"wakeReminder": message}).to_string(),
        ));
    }
    result
}

#[cfg(test)]
#[path = "delegate_wake_test.rs"]
mod tests;
