//! The Codex native control backend the session operations call: the endpoint it serves and
//! the generation gate that admits each call. No provider policy or native process ownership.
use crate::NativeAdmission;
use collaboration_protocol::{ChannelDescription, EndpointDescription, EndpointRef};

#[derive(Clone)]
pub struct NativeControlBackend {
    pub endpoint: EndpointRef,
    pub gate: crate::NativeGenerationGate,
    pub codex_home: std::path::PathBuf,
    /// The managed account whose server this is. None is the shared server.
    pub account: Option<uuid::Uuid>,
}

/// Whether callers may use the server that a gate admitted them to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendPublicity {
    Published,
    /// The endpoint directory shows another generation, or none.
    OtherGeneration,
    /// The generation is right and its payload schema is not the published one.
    OtherSchema,
}

impl NativeControlBackend {
    /// The shared server is published by the endpoint directory, which describes only that
    /// one. An account's server is published by its own gate.
    #[must_use]
    pub fn publicity(
        &self,
        endpoints: &[EndpointDescription],
        admission: &NativeAdmission,
    ) -> BackendPublicity {
        if admission.is_published_by_gate() {
            return BackendPublicity::Published;
        }
        let digest = admission
            .schemas()
            .map(|schemas| schemas.schema_digest().to_owned());
        let mut found = BackendPublicity::OtherGeneration;
        for channel in endpoints
            .iter()
            .filter(|entry| entry.endpoint == self.endpoint)
            .flat_map(|entry| &entry.channels)
        {
            if let ChannelDescription::NativeCodex {
                schema_digest,
                generation: Some(generation),
                ..
            } = channel
                && generation == admission.generation()
            {
                let shown = schema_digest.clone().map(String::from);
                if shown.is_some() && shown == digest {
                    return BackendPublicity::Published;
                }
                found = BackendPublicity::OtherSchema;
            }
        }
        found
    }

    #[must_use]
    pub fn is_published(
        &self,
        endpoints: &[EndpointDescription],
        admission: &NativeAdmission,
    ) -> bool {
        self.publicity(endpoints, admission) == BackendPublicity::Published
    }
}

#[cfg(any(test, feature = "test-support"))]
impl NativeControlBackend {
    /// A shared Codex server of a fixture on this folder.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "The fixture's fixed identifiers are valid."
    )]
    pub fn shared_for_test(
        codex_home: &std::path::Path,
        gate: crate::NativeGenerationGate,
    ) -> Self {
        let service = "01960000-0000-7000-8000-000000000003".to_owned();
        Self {
            account: None,
            endpoint: EndpointRef {
                service_id: service.try_into().expect("service ID"),
                endpoint_id: "codex-local".to_owned().try_into().expect("endpoint ID"),
            },
            gate,
            codex_home: codex_home.to_owned(),
        }
    }
}
