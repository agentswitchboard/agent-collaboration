//! `codex-router mcp-stdio-bridge`: carries an agent's stdio MCP client to one of
//! the Router's HTTP MCP endpoints (D84). An agent the Router configured starts
//! it; its stdout carries only JSON-RPC.
use collaboration_client::RexPaneOfChat;
use std::sync::Arc;
use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
};
use tokio::io::{AsyncRead, AsyncWrite};

fn rex_target(
    read: impl Fn(&str) -> Option<OsString>,
    root: impl FnOnce() -> Option<PathBuf>,
) -> Option<(RexPaneOfChat, PathBuf)> {
    Some((RexPaneOfChat::from_environment(read)?, root()?))
}

/// Carries this process's stdin and stdout to one Router MCP endpoint until
/// stdin closes; any failure is reported on stderr.
pub(crate) async fn run_mcp_stdio_bridge_process(
    url: &str,
    re2_schema_patterns: bool,
    bearer_token_file: Option<&Path>,
) -> i32 {
    run_bridge(
        url,
        re2_schema_patterns,
        bearer_token_file,
        rex_target(
            |name| std::env::var_os(name),
            crate::cli_context::default_router_root_option,
        ),
        Arc::new(router_clock::SystemRuntimeClock::new()),
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await
}

async fn run_bridge(
    url: &str,
    re2_schema_patterns: bool,
    bearer_token_file: Option<&Path>,
    rex: Option<(RexPaneOfChat, PathBuf)>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> i32 {
    use collaboration_client::mcp_stdio_bridge::{
        RouterMcpEndpointUrl, ToolSchemaPatterns, load_bearer_token_file,
        run_mcp_stdio_bridge_with_rex,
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
            run_mcp_stdio_bridge_with_rex(
                endpoint,
                patterns,
                bearer_token,
                clock,
                input,
                output,
                rex,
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

#[cfg(test)]
#[path = "mcp_stdio_bridge_command_test.rs"]
mod tests;
