//! `codex-router mcp-stdio-bridge`: carries an agent's stdio MCP client to one of
//! the Router's HTTP MCP endpoints (D84). An agent the Router configured starts
//! it; its stdout carries only JSON-RPC.
use std::{io::Write as _, path::Path};

/// Carries this process's stdin and stdout to one Router MCP endpoint until
/// stdin closes; any failure is reported on stderr.
pub(crate) async fn run_mcp_stdio_bridge_process(
    url: &str,
    re2_schema_patterns: bool,
    bearer_token_file: Option<&Path>,
) -> i32 {
    use collaboration_client::mcp_stdio_bridge::{
        RouterMcpEndpointUrl, ToolSchemaPatterns, load_bearer_token_file,
        run_mcp_stdio_bridge_with_bearer_token,
    };
    let patterns = if re2_schema_patterns {
        ToolSchemaPatterns::Re2
    } else {
        ToolSchemaPatterns::AsServed
    };
    let result = match (
        RouterMcpEndpointUrl::parse(url),
        bearer_token_file.map(load_bearer_token_file).transpose(),
    ) {
        (Ok(endpoint), Ok(bearer_token)) => {
            run_mcp_stdio_bridge_with_bearer_token(
                endpoint,
                patterns,
                bearer_token,
                std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
                tokio::io::stdin(),
                tokio::io::stdout(),
            )
            .await
        }
        (Err(error), _) | (_, Err(error)) => Err(error),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "mcp-stdio-bridge: {error}");
            2
        }
    }
}
