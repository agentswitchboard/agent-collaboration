#[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
fn target() -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89".to_owned())
                .expect("service"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint"),
        },
        session_id: SessionId::try_from("fixture-session".to_owned()).expect("session"),
    }
}

#[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
fn binding(target: &SessionRef) -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: target.endpoint.clone(),
        binding_id: ProviderBindingId::try_from("claude-fixture-binding".to_owned())
            .expect("binding"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::ClaudeCode,
            runtime_name: NonEmptyText::try_from("claude-fixture".to_owned()).expect("runtime"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: UuidIdentity::try_from(
                "1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80".to_owned(),
            )
            .expect("epoch"),
            generation: GenerationNumber::try_from(1).expect("generation"),
        },
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Prompt,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities"),
    }
}

fn steering_fixture(event_socket: &Path) -> ExternalProviderLaunch {
    provider_fixture_launch::launch(
        "provider-steering-route-agent.ts",
        vec![
            "active".to_owned(),
            event_socket.to_string_lossy().into_owned(),
        ],
    )
}

#[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
async fn prepared_route(
    root: &Path,
    launch: ExternalProviderLaunch,
) -> (
    ProviderAcpDeliveryRoute,
    Arc<ExternalProviderSupervisor>,
    SessionRef,
    CodexGeneration,
    tokio_util::sync::CancellationToken,
) {
    let fixture_clock = crate::provider_test_clock();
    let target = target();
    let binding = binding(&target);
    let generation = binding.generation.clone();
    let runtime = ExternalProviderRuntime::initialize(
        launch,
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await
    .expect("fixture provider");
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("session record");
    let fixture_retirement = runtime.retirement();
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
            Arc::clone(&store),
            fixture_clock.clone(),
        )
        .expect("supervisor"),
    );
    let created = supervisor
        .open_provider_fixture(&target.endpoint, PathBuf::from("/tmp"))
        .await
        .expect("session/new");
    assert_eq!(created, String::from(target.session_id.clone()));
    let directory = EndpointDirectory::new(target.endpoint.service_id.clone());
    directory
        .publish(EndpointDescription {
            endpoint: target.endpoint.clone(),
            label: NonEmptyText::try_from("Claude Code".to_owned()).expect("label"),
            availability: EndpointAvailability::Available {
                observed_at: ObservationTimestamp::try_from("2026-09-24T12:00:00Z".to_owned())
                    .expect("time"),
            },
            channels: vec![ChannelDescription::ExternalProvider {
                transport: ProviderTransport::StdioAcp,
                binding_id: binding.binding_id,
                binding_generation: binding.generation.generation,
                runtime: binding.runtime,
                capabilities: binding.capabilities,
                auto_realization: None,
            }],
        })
        .expect("endpoint");
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        directory,
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    (route, supervisor, target, generation, fixture_retirement)
}

#[derive(Clone, Copy)]
enum IdleSteeringScenario {
    SteerOnly,
    AutoStartsPrompt,
}
