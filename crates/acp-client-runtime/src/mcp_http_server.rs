//! The Router's MCP servers a provider session is configured with: each one's
//! name, the HTTP URL it is served on, and, for an agent without HTTP MCP, the
//! stdio command that carries the agent to that same URL (D84).

use agent_client_protocol::schema::v1::{HttpHeader, McpServer, McpServerHttp, McpServerStdio};
use std::path::PathBuf;
use switchboard_harness_contracts::McpSessionAuth;

/// A Router MCP server handed to every session the provider opens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpHttpServer {
    pub name: String,
    pub url: String,
    /// The stdio form offered when the agent advertises no HTTP MCP.
    pub stdio_bridge: Option<McpStdioBridge>,
    /// Every tool this server serves: the closed catalog of Router tools a
    /// permission request may name to be answered without a person.
    pub tool_names: Vec<String>,
}

/// One of the Router's own MCP tools, as a session carries it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct RouterMcpTool {
    pub(crate) server: String,
    pub(crate) tool: String,
}

/// The command that carries a stdio MCP client to one Router HTTP MCP
/// endpoint; the endpoint follows as `--url <url>`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpStdioBridge {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
}

impl McpHttpServer {
    #[must_use]
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            url: url.into(),
            stdio_bridge: None,
            tool_names: Vec::new(),
        }
    }

    /// The same server, serving exactly `tool_names`.
    #[must_use]
    pub fn with_tool_names(mut self, tool_names: Vec<String>) -> Self {
        self.tool_names = tool_names;
        self
    }

    /// The same server, also reachable over stdio through `bridge`.
    #[must_use]
    pub fn with_stdio_bridge(mut self, bridge: McpStdioBridge) -> Self {
        self.stdio_bridge = Some(bridge);
        self
    }

    fn http_with_auth(&self, auth: Option<&McpSessionAuth>) -> McpServer {
        let mut server = McpServerHttp::new(self.name.clone(), self.url.clone());
        if let Some(auth) = auth {
            server = server.headers(vec![HttpHeader::new(
                "Authorization",
                format!("Bearer {}", auth.bearer_token()),
            )]);
        }
        McpServer::Http(server)
    }

    fn stdio_with_auth(
        &self,
        patterns: crate::McpToolSchemaPatterns,
        auth: Option<&McpSessionAuth>,
    ) -> Option<McpServer> {
        let bridge = self.stdio_bridge.as_ref()?;
        let mut arguments = bridge.arguments.clone();
        if patterns == crate::McpToolSchemaPatterns::Re2 {
            arguments.push("--re2-schema-patterns".to_owned());
        }
        arguments.extend(["--url".to_owned(), self.url.clone()]);
        if let Some(token_file) = auth.and_then(McpSessionAuth::stdio_token_file) {
            arguments.extend([
                "--bearer-token-file".to_owned(),
                token_file.to_string_lossy().into_owned(),
            ]);
        }
        Some(McpServer::Stdio(
            McpServerStdio::new(self.name.clone(), bridge.executable.clone()).args(arguments),
        ))
    }
}

/// The Router MCP servers one connection may configure its sessions with.
#[derive(Clone, Debug, Default)]
pub(crate) struct RouterMcpServers(Vec<McpHttpServer>);

/// The servers a connection's sessions carry, as the agent's hello allows.
#[derive(Clone, Debug, Default)]
pub(crate) struct InjectedMcpServers {
    /// Each server's request form.
    #[cfg(test)]
    pub(crate) servers: Vec<McpServer>,
    /// The Router's own tools on the servers carried, and nothing else.
    pub(crate) router_tools: Vec<RouterMcpTool>,
}

impl RouterMcpServers {
    pub(crate) fn new(servers: Vec<McpHttpServer>) -> Self {
        Self(servers)
    }

    /// Per-session MCP server list carrying optional Hop 1 bearer proof:
    /// HTTP `Authorization: Bearer` headers for HTTP MCP agents, or
    /// `--bearer-token-file <0600-path>` for stdio-bridged agents.
    pub(crate) fn for_session(
        &self,
        supports_mcp_http: bool,
        patterns: crate::McpToolSchemaPatterns,
        auth: Option<&McpSessionAuth>,
    ) -> Vec<McpServer> {
        self.0
            .iter()
            .filter_map(|server| {
                if supports_mcp_http {
                    Some(server.http_with_auth(auth))
                } else {
                    server.stdio_with_auth(patterns, auth)
                }
            })
            .collect()
    }

    /// Over HTTP when the agent advertises HTTP MCP; otherwise over stdio
    /// for each server that has a bridge, its tool schemas in the agent's
    /// `patterns` dialect; otherwise none.
    pub(crate) fn for_agent(
        &self,
        supports_mcp_http: bool,
        patterns: crate::McpToolSchemaPatterns,
    ) -> InjectedMcpServers {
        let mut injected = InjectedMcpServers::default();
        for server in &self.0 {
            let form = if supports_mcp_http {
                Some(server.http_with_auth(None))
            } else {
                server.stdio_with_auth(patterns, None)
            };
            if let Some(form) = form {
                #[cfg(test)]
                injected.servers.push(form);
                #[cfg(not(test))]
                let _ = form;
                injected
                    .router_tools
                    .extend(server.tool_names.iter().map(|tool| RouterMcpTool {
                        server: server.name.clone(),
                        tool: tool.clone(),
                    }));
            }
        }
        injected
    }
}

#[cfg(test)]
#[path = "mcp_http_server_test.rs"]
mod tests;
