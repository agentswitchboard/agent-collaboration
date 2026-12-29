use super::{required_tool_server_failure, response_limit};
use serde_json::json;
use std::time::Duration;

#[test]
fn codexs_reason_is_kept_without_paths_and_tokens() {
    // Codex 0.179.0's answer, with a path and a token that it could name one day.
    let rejection = json!({"code": -32603, "message": "error creating thread: Fatal error: Failed to initialize session: required MCP servers failed to initialize: router-session: No such file or directory (os error 2) /Users/person/bridge sb_mcp_0123"});

    assert_eq!(
        required_tool_server_failure(&rejection).as_deref(),
        Some(
            "required MCP servers failed to initialize: router-session: No such file or directory (os error 2) (left out) (left out)"
        )
    );
}

#[test]
fn another_rejection_is_not_about_tool_servers() {
    for rejection in [
        json!({"code": -32600, "message": "no rollout found for thread id x"}),
        json!({"code": -32600}),
    ] {
        assert_eq!(required_tool_server_failure(&rejection), None);
    }
}

/// Measured with Codex 0.179.0: it refuses a thread whose server never comes after 60.5 seconds.
#[test]
fn a_request_that_loads_a_thread_outlasts_codexs_wait_for_its_servers() {
    for method in ["thread/start", "thread/resume", "thread/fork"] {
        assert!(
            response_limit(method) > Duration::from_millis(60_500),
            "{method}"
        );
    }
    assert_eq!(response_limit("turn/start"), Duration::from_secs(30));
}
