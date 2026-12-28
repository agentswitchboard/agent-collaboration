//! Codex's answer to a thread whose required tool servers do not come.
use serde_json::Value;
use std::time::Duration;

/// Codex starts a required server twice and gives each start 30 seconds.
const CODEX_WAITS_FOR_REQUIRED_SERVERS: Duration = Duration::from_secs(60);
const USUAL_RESPONSE_LIMIT: Duration = Duration::from_secs(30);

/// How long Codex may take to answer `method`. A request that loads a thread has to outlast
/// Codex's own wait, or its reason is lost and the outcome is unknown.
pub(crate) fn response_limit(method: &str) -> Duration {
    if matches!(method, "thread/start" | "thread/resume" | "thread/fork") {
        CODEX_WAITS_FOR_REQUIRED_SERVERS + USUAL_RESPONSE_LIMIT
    } else {
        USUAL_RESPONSE_LIMIT
    }
}

/// Why Codex did not open a thread, in its own words, when a required tool server is the cause.
/// `None` for every other rejection. Words that can hold a path or a token are left out.
#[must_use]
pub fn required_tool_server_failure(rejection: &Value) -> Option<String> {
    const MARK: &str = "required MCP servers failed to initialize";
    let message = rejection.get("message")?.as_str()?;
    let reason = message.get(message.find(MARK)?..)?;
    let words = reason.split_whitespace().map(|word| {
        if word.contains('/') || word.contains("sb_") {
            "(left out)"
        } else {
            word
        }
    });
    Some(words.collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
#[path = "required_tool_servers_test.rs"]
mod tests;
