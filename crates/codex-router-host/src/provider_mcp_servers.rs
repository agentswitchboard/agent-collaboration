//! Which of the Router's MCP endpoints a harness session is configured with (R17), and the
//! named HTTP servers those become in its session requests.
use acp_client_runtime::McpHttpServer;
use collaboration_protocol::{McpEndpoint, McpEndpointSelectors};

/// The endpoints a harness is configured with, in order and each once. Every harness gets all
/// three until a client's configuration narrows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HarnessMcpEndpoints(Vec<McpEndpoint>);

impl Default for HarnessMcpEndpoints {
    fn default() -> Self {
        Self(McpEndpoint::ALL.to_vec())
    }
}

impl HarnessMcpEndpoints {
    /// Only `endpoints`, in the order given; a repeat is configured once.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "narrowing is configured per client later")
    )]
    pub(crate) fn only(endpoints: impl IntoIterator<Item = McpEndpoint>) -> Self {
        let mut chosen = Vec::new();
        for endpoint in endpoints {
            if !chosen.contains(&endpoint) {
                chosen.push(endpoint);
            }
        }
        Self(chosen)
    }

    /// The named servers a harness session gets, each at its endpoint's URL in `urls`.
    pub(crate) fn servers(&self, urls: &McpEndpointSelectors) -> Vec<McpHttpServer> {
        self.0
            .iter()
            .map(|endpoint| {
                McpHttpServer::new(
                    harness_server_name(*endpoint),
                    urls.selector(*endpoint).url.clone(),
                )
            })
            .collect()
    }
}

/// The name a harness shows for one endpoint's MCP server; its tools appear under it.
pub(crate) const fn harness_server_name(endpoint: McpEndpoint) -> &'static str {
    match endpoint {
        McpEndpoint::Session => "router-session",
        McpEndpoint::Coordination => "router-coordination",
        McpEndpoint::Workspace => "router-workspace",
    }
}

#[cfg(test)]
#[path = "provider_mcp_servers_test.rs"]
mod tests;
