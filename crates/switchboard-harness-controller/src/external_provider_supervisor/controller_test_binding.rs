use collaboration_protocol::*;
fn endpoint() -> EndpointRef {
    EndpointRef {
        service_id: UuidIdentity::try_from("0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89".to_owned())
            .expect("service ID"),
        endpoint_id: EndpointId::try_from("cursor-local".to_owned()).expect("endpoint ID"),
    }
}

fn generation() -> CodexGeneration {
    CodexGeneration {
        service_epoch: UuidIdentity::try_from("1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80".to_owned())
            .expect("service epoch"),
        generation: GenerationNumber::try_from(1).expect("generation"),
    }
}

pub(crate) fn binding() -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: endpoint(),
        binding_id: ProviderBindingId::try_from("cursor-binding".to_owned()).expect("binding ID"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::Cursor.into(),
            runtime_name: NonEmptyText::try_from("cursor".to_owned()).expect("runtime name"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: generation(),
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities"),
    }
}
