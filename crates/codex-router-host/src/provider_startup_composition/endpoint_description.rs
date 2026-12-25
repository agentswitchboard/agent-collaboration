//! Switchboard endpoint availability, generation and advertised capabilities.
use crate::built_in_provider_profile::built_in_provider_profile;
use collaboration_protocol::{
    EndpointAvailability, EndpointDescription, EndpointId, EndpointRef, GenerationNumber,
    NonEmptyText, ObservationTimestamp, ProviderCapabilities, ProviderCapability,
    ProviderCapabilityEvidence, ProviderCapabilityName, ProviderCapabilityStatus, ProviderKind,
    UuidIdentity,
};
use std::io;
pub(super) fn provider_startup_failure_reason(
    executable: &str,
    error: &crate::ExternalProviderRuntimeError,
) -> String {
    format!("provider launch or initialize failed for {executable}: {error}")
}

pub(super) fn unavailable_endpoint(
    service_id: &UuidIdentity,
    provider: &crate::LaunchProvider,
    reason: NonEmptyText,
    fix: NonEmptyText,
    clock: &dyn router_clock::RuntimeClock,
) -> io::Result<EndpointDescription> {
    let (endpoint_id, label) = match provider {
        crate::LaunchProvider::BuiltIn(kind) => (
            kind.canonical_endpoint_id().to_owned(),
            built_in_provider_profile(*kind).label,
        ),
        crate::LaunchProvider::Custom { id, name, .. } => (id.endpoint_id(), name.as_str()),
    };
    Ok(EndpointDescription {
        endpoint: EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: EndpointId::try_from(endpoint_id).map_err(io::Error::other)?,
        },
        label: text(label)?,
        availability: EndpointAvailability::Unavailable {
            observed_at: observed_at(clock)?,
            reason,
            fix: Some(fix),
        },
        channels: Vec::new(),
    })
}

pub(super) fn observed_at(
    clock: &dyn router_clock::RuntimeClock,
) -> io::Result<ObservationTimestamp> {
    ObservationTimestamp::try_from(
        clock
            .utc_now()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
    .map_err(io::Error::other)
}

pub(super) fn text(value: &str) -> io::Result<NonEmptyText> {
    NonEmptyText::try_from(value.to_owned()).map_err(io::Error::other)
}

pub(super) fn generation_number(provider: ProviderKind) -> io::Result<GenerationNumber> {
    GenerationNumber::try_from(built_in_provider_profile(provider).generation_ordinal)
        .map_err(io::Error::other)
}

/// How an agent's sessions reach the Router's MCP endpoints, if at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CollaborationMcpRoute {
    /// The agent advertised HTTP MCP.
    AdvertisedHttp,
    /// Every ACP agent runs client-supplied stdio MCP servers; the Router
    /// supplies its bridge.
    RouterStdioBridge,
    Unavailable,
}

pub(super) const fn collaboration_mcp_route(
    supports_mcp_http: bool,
    has_stdio_bridge: bool,
) -> CollaborationMcpRoute {
    match (supports_mcp_http, has_stdio_bridge) {
        (true, _) => CollaborationMcpRoute::AdvertisedHttp,
        (false, true) => CollaborationMcpRoute::RouterStdioBridge,
        (false, false) => CollaborationMcpRoute::Unavailable,
    }
}

pub(super) fn provider_capabilities(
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
