//! Which of the Router's MCP endpoints a harness session is configured with (R17), and the
//! named HTTP servers those become in its session requests.
use acp_client_runtime::McpHttpServer;
use collaboration_protocol::McpEndpoint;
use std::net::SocketAddr;
use switchboard_harness_baseline::{CONNECTORS_SERVER, RouterEndpoints, RouterTools};

/// The endpoints a harness is configured with, in order and each once. Every harness gets the
/// three with the Router's own tools, and with accounts on the connectors too: per-client
/// narrowing waits for session auth (R17 "enforced once session auth exists"; mac-cutover/D35,
/// DEL-14), so no stored setting selects a subset yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HarnessMcpEndpoints(Vec<McpEndpoint>);

impl HarnessMcpEndpoints {
    /// Connector tokens belong to this Mac's enrollment, which only accounts bring.
    pub(crate) fn for_accounts(accounts_on: bool) -> Self {
        Self(if accounts_on {
            McpEndpoint::ALL.to_vec()
        } else {
            McpEndpoint::WITH_ROUTER_TOOLS.to_vec()
        })
    }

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

    /// The named servers a harness session gets, each at its endpoint's URL.
    pub(crate) fn servers(&self, url: impl Fn(McpEndpoint) -> String) -> Vec<McpHttpServer> {
        self.0
            .iter()
            .map(|endpoint| {
                McpHttpServer::new(harness_server_name(*endpoint), url(*endpoint))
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
        McpEndpoint::Connectors => CONNECTORS_SERVER,
    }
}

const fn endpoint_of(tools: RouterTools) -> McpEndpoint {
    match tools {
        RouterTools::Session => McpEndpoint::Session,
        RouterTools::Coordination => McpEndpoint::Coordination,
        RouterTools::Workspace => McpEndpoint::Workspace,
    }
}

/// Where the Router that listens at `address` serves its own tools.
#[must_use]
pub fn router_endpoints(address: SocketAddr) -> RouterEndpoints {
    RouterEndpoints::at(address, |tools| endpoint_of(tools).path())
}

#[cfg(test)]
#[path = "provider_mcp_servers_test.rs"]
mod tests;
