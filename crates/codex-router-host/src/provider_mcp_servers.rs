//! Which of the Router's MCP endpoints a harness session is configured with (R17), and the
//! named HTTP servers those become in its session requests.
use acp_client_runtime::McpHttpServer;
use collaboration_protocol::{McpEndpoint, McpEndpointSelectors};
use switchboard_harness_baseline::RouterTools;

/// The endpoints a harness is configured with, in order and each once. Every harness gets all
/// three: per-client narrowing waits for session auth (R17 "enforced once session auth
/// exists"; mac-cutover/D35, DEL-14), so no stored setting selects a subset yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HarnessMcpEndpoints(Vec<McpEndpoint>);

impl Default for HarnessMcpEndpoints {
    fn default() -> Self {
        Self(McpEndpoint::ALL.to_vec())
    }
}

impl HarnessMcpEndpoints {
    /// Only `endpoints`, in the order given; a repeat is configured once. Test-only until a
    /// client's configuration can choose a subset.
    #[cfg(test)]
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
                .with_tool_names(collaboration_mcp::endpoint_tool_names(*endpoint))
            })
            .collect()
    }
}

/// The name a harness shows for one endpoint's MCP server; its tools appear under it.
pub(crate) const fn harness_server_name(endpoint: McpEndpoint) -> &'static str {
    match endpoint {
        McpEndpoint::Session => RouterTools::Session.session_server(),
        McpEndpoint::Coordination => RouterTools::Coordination.session_server(),
        McpEndpoint::Workspace => RouterTools::Workspace.session_server(),
    }
}

#[cfg(test)]
#[path = "provider_mcp_servers_test.rs"]
mod tests;
