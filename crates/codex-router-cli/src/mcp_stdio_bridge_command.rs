//! `codex-router mcp-stdio-bridge`: carries an agent's stdio MCP client to one of
//! the Router's HTTP MCP endpoints (D84). An agent the Router configured starts
//! it; its stdout carries only JSON-RPC.
use std::io::Write as _;

/// Carries this process's stdin and stdout to one Router MCP endpoint until
/// stdin closes; any failure is reported on stderr.
pub(crate) async fn run_mcp_stdio_bridge_process(url: &str, re2_schema_patterns: bool) -> i32 {
    use collaboration_client::mcp_stdio_bridge::{
        RouterMcpEndpointUrl, ToolSchemaPatterns, run_mcp_stdio_bridge,
    };
    let patterns = if re2_schema_patterns {
        ToolSchemaPatterns::Re2
    } else {
        ToolSchemaPatterns::AsServed
    };
    let result = match RouterMcpEndpointUrl::parse(url) {
        Ok(endpoint) => {
            run_mcp_stdio_bridge(
                endpoint,
                patterns,
                std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
                tokio::io::stdin(),
                tokio::io::stdout(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "mcp-stdio-bridge: {error}");
            2
        }
    }
}
