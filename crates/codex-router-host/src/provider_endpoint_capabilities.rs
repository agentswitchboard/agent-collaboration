//! What an endpoint publishes about its program. The endpoint's start and every later start
//! of a worker ask the same rule.
use collaboration_protocol::{
    ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus,
};
use std::io;

/// The capabilities an endpoint publishes for what its program told.
pub(crate) fn published_capabilities(
    admission: &acp_client_runtime::ExternalProviderAdmission,
    has_stdio_bridge: bool,
) -> std::io::Result<collaboration_protocol::ProviderCapabilities> {
    provider_capabilities(
        admission.supports_load,
        collaboration_mcp_route(admission.supports_mcp_http, has_stdio_bridge),
    )
}

/// How an agent's sessions reach the Router's MCP endpoints, if at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CollaborationMcpRoute {
    /// The agent advertised HTTP MCP.
    AdvertisedHttp,
    /// Every ACP agent runs client-supplied stdio MCP servers; the Router
    /// supplies its bridge.
    RouterStdioBridge,
    Unavailable,
}

const fn collaboration_mcp_route(
    supports_mcp_http: bool,
    has_stdio_bridge: bool,
) -> CollaborationMcpRoute {
    match (supports_mcp_http, has_stdio_bridge) {
        (true, _) => CollaborationMcpRoute::AdvertisedHttp,
        (false, true) => CollaborationMcpRoute::RouterStdioBridge,
        (false, false) => CollaborationMcpRoute::Unavailable,
    }
}

fn provider_capabilities(
    supports_load: bool,
    collaboration_mcp: CollaborationMcpRoute,
) -> io::Result<ProviderCapabilities> {
    ProviderCapabilities::try_from(vec![
        ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Prompt,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Load,
            status: if supports_load {
                ProviderCapabilityStatus::Supported
            } else {
                ProviderCapabilityStatus::Unsupported
            },
            evidence: if supports_load {
                ProviderCapabilityEvidence::Advertised
            } else {
                ProviderCapabilityEvidence::NotAvailable
            },
        },
        ProviderCapability {
            name: ProviderCapabilityName::Cancel,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Permissions,
            status: ProviderCapabilityStatus::Unverified,
            evidence: ProviderCapabilityEvidence::NotAvailable,
        },
        ProviderCapability {
            name: ProviderCapabilityName::CollaborationMcp,
            status: match collaboration_mcp {
                CollaborationMcpRoute::AdvertisedHttp
                | CollaborationMcpRoute::RouterStdioBridge => ProviderCapabilityStatus::Supported,
                CollaborationMcpRoute::Unavailable => ProviderCapabilityStatus::Unsupported,
            },
            evidence: match collaboration_mcp {
                CollaborationMcpRoute::AdvertisedHttp => ProviderCapabilityEvidence::Advertised,
                CollaborationMcpRoute::RouterStdioBridge => {
                    ProviderCapabilityEvidence::RouterQualified
                }
                CollaborationMcpRoute::Unavailable => ProviderCapabilityEvidence::NotAvailable,
            },
        },
        ProviderCapability {
            name: ProviderCapabilityName::CallerDetach,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::RouterQualified,
        },
    ])
    .map_err(io::Error::other)
}
