impl LiveSessionOwnershipCheck for NoLivePeer {
    fn check<'a>(
        &'a self,
        _target: &'a collaboration_protocol::SessionRef,
    ) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}

struct CommandPortRig {
    _root: tempfile::TempDir,
    receipt: PathBuf,
    port: Arc<HostSessionCommandPort>,
    hub: Arc<ProviderSessionEventHub>,
    supervisor: Arc<ExternalProviderSupervisor>,
    clock: Arc<router_clock::ManualClock>,
    board_target: BoardSessionRef,
    actor: Identity,
}

fn protocol_target(session_id: &str) -> collaboration_protocol::SessionRef {
    collaboration_protocol::SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: SERVICE_ID.to_owned().try_into().expect("service ID"),
            endpoint_id: EndpointId::try_from("cursor-local".to_owned()).expect("endpoint ID"),
        },
        session_id: SessionId::try_from(session_id.to_owned()).expect("session ID"),
    }
}

fn provider_binding(target: &collaboration_protocol::SessionRef) -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: target.endpoint.clone(),
        binding_id: ProviderBindingId::try_from("n4-tap-binding".to_owned()).expect("binding ID"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::Cursor.into(),
            runtime_name: NonEmptyText::try_from("n4-tap".to_owned()).expect("runtime name"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: "1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80"
                .to_owned()
                .try_into()
                .expect("service epoch"),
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

fn endpoint_directory(binding: &ProviderBindingIdentity) -> EndpointDirectory {
    let directory = EndpointDirectory::new(binding.endpoint.service_id.clone());
    directory
        .publish(EndpointDescription {
            endpoint: binding.endpoint.clone(),
            label: NonEmptyText::try_from("Cursor".to_owned()).expect("label"),
            availability: EndpointAvailability::Available {
                observed_at: ObservationTimestamp::try_from("2026-09-24T12:00:00Z".to_owned())
                    .expect("time"),
            },
            channels: vec![ChannelDescription::ExternalProvider {
                transport: ProviderTransport::StdioAcp,
                binding_id: binding.binding_id.clone(),
                binding_generation: binding.generation.generation,
                runtime: binding.runtime.clone(),
                capabilities: binding.capabilities.clone(),
                auto_realization: None,
            }],
        })
        .expect("endpoint");
    directory
}

enum AgentFixture {
    Behavior {
        agent_case: &'static str,
        with_release_file: bool,
    },
    ScriptedSteering,
    LiteralSteering(literal_steer::PeerSteerBehavior),
    TurnFollowUp(FixtureTurnEnding),
}

#[derive(Clone, Copy)]
enum FixtureTurnEnding {
    EndTurn,
    Refusal,
    Lost,
}

fn turn_follow_up_launch(
    receipt: &std::path::Path,
    ending: FixtureTurnEnding,
) -> ExternalProviderLaunch {
    use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
    use serde_json::json;

    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({}))
        .respond("init", json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}, "agentInfo": {"name":"turn-fixture", "version":"1"}}))
        .expect_request("new", "session/new", json!({}))
        .respond("new", json!({"sessionId":"fixture-session"}))
        .expect_recorded_request("foreground", "session/prompt", json!({}), &receipt.with_extension("prompt"))
        .wait_for_socket_signal(&receipt.with_extension("foreground.sock"));
    let script = match ending {
        FixtureTurnEnding::EndTurn => {
            script.respond("foreground", json!({"stopReason":"end_turn"}))
        }
        FixtureTurnEnding::Refusal => script.respond("foreground", json!({"stopReason":"refusal"})),
        FixtureTurnEnding::Lost => script.respond_error("foreground", -32603),
    };
    script
        .expect_recorded_request(
            "successor",
            "session/prompt",
            json!({}),
            &receipt.with_extension("successor"),
        )
        .wait_for_socket_signal(&receipt.with_extension("successor.sock"))
        .respond("successor", json!({"stopReason":"end_turn"}))
        .launch()
}

fn scripted_steering_launch(receipt: &std::path::Path) -> ExternalProviderLaunch {
    let steps = serde_json::json!([
        {"action":"expect_request","requestName":"init","method":"initialize","params":{}},
        {"action":"respond","requestName":"init","result":{
            "protocolVersion":1,"agentCapabilities":{},
            "agentInfo":{"name":"n4-steering-fixture","version":"1"},
            "_meta":{"steering":{"supported":true}}}},
        {"action":"expect_request","requestName":"new","method":"session/new","params":{}},
        {"action":"respond","requestName":"new","result":{"sessionId":"fixture-session"}},
        {"action":"expect_request","requestName":"prompt","method":"session/prompt","params":{}},
        {"action":"expect_request","requestName":"steer","method":"_session/steering","params":{},
            "recordPath":receipt},
        {"action":"respond","requestName":"steer","result":{"outcome":"injected"}},
        {"action":"respond","requestName":"prompt","result":{"stopReason":"end_turn"}},
    ]);
    ExternalProviderLaunch {
        env_policy: Default::default(),
        executable: "node".into(),
        arguments: vec![SCRIPTED_AGENT.to_owned(), steps.to_string()],
        environment: vec![],
        persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
    }
}
