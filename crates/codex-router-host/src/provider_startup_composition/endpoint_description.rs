//! Switchboard endpoint availability and generation.
use crate::built_in_provider_profile::built_in_provider_profile;
use collaboration_protocol::{
    EndpointAvailability, EndpointDescription, EndpointId, EndpointRef, GenerationNumber,
    NonEmptyText, ObservationTimestamp, ProviderKind, UuidIdentity,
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
    provider: ProviderKind,
    reason: NonEmptyText,
    fix: NonEmptyText,
    clock: &dyn router_clock::RuntimeClock,
) -> io::Result<EndpointDescription> {
    let profile = built_in_provider_profile(provider);
    let (endpoint_id, label) = (provider.canonical_endpoint_id(), profile.label);
    Ok(EndpointDescription {
        endpoint: EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).map_err(io::Error::other)?,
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
