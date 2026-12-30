use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, ConversationCreateRequest,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, DeliveryOutcome,
    EndpointAvailability, EndpointId, EndpointRef, MessageContent, MessageText, OperationId,
    PositiveSeconds, ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionId,
    SessionRef,
};
use std::os::unix::fs::PermissionsExt as _;

use crate::provider_conversation_submission;
use provider_conversation_submission::{submit_provider_create, submit_provider_prompt};

#[tokio::test]
async fn collaboration_api_reaches_host_owned_provider_and_reuses_target() {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .try_init();
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let provider = root.path().join("provider.ts");
    node_test_fixture::write_node_fixture(
        &provider,
        "host-composition-agent.ts",
        &serde_json::json!({"mode":"composition"}),
    )
    .expect("provider fixture");
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o700))
        .expect("provider executable");

    let runtime = CollaborationRuntime::start_isolated_fixture_without_central_auth(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: root.path().to_owned(),
            codex_home: root.path().to_owned(),
            backend_socket: root.path().join("backend.sock"),
            mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        },
        vec![ExternalProviderStartup::Launch({
            let mut binding = ExternalProviderLaunchBinding::claude(provider, Vec::new())
                .expect("provider binding");
            codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                root.path(),
                &mut binding.launch.environment,
            )
            .expect("declare test-owned global Claude executable");
            binding
        })],
    )
    .await
    .expect("collaboration runtime");
    let client = CollaborationClient::connect(root.path(), "provider-composition", "1")
        .await
        .expect("collaboration API client");
    let inventory = client.list_endpoints().await.expect("endpoint inventory");
    let provider_endpoint = inventory
        .endpoints
        .iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
        .expect("provider endpoint");
    let generation_number = provider_endpoint
        .channels
        .iter()
        .find_map(|channel| match channel {
            ChannelDescription::ExternalProvider {
                binding_generation, ..
            } => Some(*binding_generation),
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!(
                "provider generation missing; channels={:?}",
                provider_endpoint.channels
            )
        });
    // R7: the endpoint list says how this agent's auto mode treats outside
    // actions, from the binding's own behaviour (Claude's own auto: not
    // established, D1 Change 1).
    assert!(
        provider_endpoint.channels.iter().any(|channel| matches!(
            channel,
            ChannelDescription::ExternalProvider {
                auto_realization: Some(collaboration_protocol::ProviderAutoRealization::Unknown),
                ..
            }
        )),
        "channels={:?}",
        provider_endpoint.channels
    );
    let generation = CodexGeneration {
        service_epoch: inventory.service_epoch,
        generation: generation_number,
    };
    let actor = SessionRef {
        endpoint: EndpointRef {
            service_id: provider_endpoint.endpoint.service_id.clone(),
            endpoint_id: EndpointId::try_from("codex-local".to_owned()).expect("actor endpoint"),
        },
        session_id: SessionId::try_from("composition-caller".to_owned()).expect("actor session"),
    };
    let create_operation = OperationId::generate();
    submit_provider_create(
        &client,
        ConversationCreateRequest {
            session_kind: None,
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..collaboration_protocol::ProviderRequestedSettings::default()
            }),
            operation_id: create_operation.clone(),
            endpoint: provider_endpoint.endpoint.clone(),
            generation: Some(generation.clone()),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("working directory"),
            created_by: actor.clone().into(),
            approver: actor.clone().into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },

            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await
    .expect("create admitted");
    let create = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id: create_operation,
            timeout_seconds: PositiveSeconds::try_from(3).expect("timeout"),
        })
        .await
        .expect("create settlement");
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = create.output
    else {
        panic!("create did not return its provider target")
    };

    let prompt_operation = OperationId::generate();
    submit_provider_prompt(
        &client,
        ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            input_id: None,
            operation_id: prompt_operation.clone(),
            target: target.clone(),
            generation: Some(generation),
            requested_by: actor.clone().into(),
            approver: actor.clone().into(),
            prompt: MessageContent::Agent {
                sender: actor,
                text: MessageText::try_from("composition prompt".to_owned()).expect("prompt"),
            },
        },
    )
    .await
    .expect("prompt admitted");
    let prompt = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id: prompt_operation,
            timeout_seconds: PositiveSeconds::try_from(3).expect("timeout"),
        })
        .await
        .expect("prompt settlement");
    assert!(matches!(
        prompt.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted {
                target: settled_target,
                ..
            }
        } if settled_target == target
    ));

    let receipt =
        crate::session_message_route_composition::route_fixture::deliver(&runtime, target).await;
    assert!(
        matches!(receipt.outcome, DeliveryOutcome::Started),
        "{receipt:?}"
    );

    runtime.shutdown().await.expect("runtime shutdown");
}

#[tokio::test]
async fn provider_process_exit_retires_advertisement_and_rejects_new_admission() {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .try_init();
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let provider = root.path().join("exit-provider.ts");
    let barrier_path = root.path().join("exit-barrier.sock");
    let barrier = tokio::net::UnixListener::bind(&barrier_path).expect("provider exit barrier");
    node_test_fixture::write_node_fixture(
        &provider,
        "host-composition-agent.ts",
        &serde_json::json!({"mode":"exit"}),
    )
    .expect("provider fixture");
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o700))
        .expect("provider executable");
    let start = CollaborationRuntime::start_with_external_providers(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: root.path().to_owned(),
            codex_home: root.path().to_owned(),
            backend_socket: root.path().join("backend.sock"),
            mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        },
        vec![ExternalProviderStartup::Launch({
            let mut binding = ExternalProviderLaunchBinding::claude(
                provider,
                vec![barrier_path.display().to_string()],
            )
            .expect("binding");
            codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                root.path(),
                &mut binding.launch.environment,
            )
            .expect("declare test-owned global Claude executable");
            binding
        })],
    );
    tokio::pin!(start);
    let (provider_barrier, _) = tokio::select! {
        accepted = barrier.accept() => accepted.expect("provider reached exit barrier"),
        result = &mut start => panic!("provider startup finished before barrier: {}", match result { Ok(_) => "Ok".to_owned(), Err(error) => error.to_string() }),
    };
    let mut provider_barrier = provider_barrier.into_std().expect("blocking exit barrier");
    provider_barrier
        .set_nonblocking(false)
        .expect("blocking exit barrier");
    let mut process_id_bytes = [0_u8; 4];
    std::io::Read::read_exact(&mut provider_barrier, &mut process_id_bytes)
        .expect("fixture process id");
    let process_id = rustix::process::Pid::from_raw(
        i32::try_from(u32::from_be_bytes(process_id_bytes)).expect("fixture process id range"),
    )
    .expect("positive fixture process id");
    std::io::Write::write_all(&mut provider_barrier, &[1]).expect("release provider exit");
    // Keep the child waitable while ensuring exit wins before Tokio polls stdout again.
    rustix::process::waitid(
        rustix::process::WaitId::Pid(process_id),
        rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
    )
    .expect("fixture process exit")
    .expect("fixture exit status");
    let mut runtime = start.await.expect("runtime");
    let service_id = runtime.service_id().clone();
    let service_epoch = runtime.service_epoch().clone();
    let client = CollaborationClient::connect(root.path(), "retirement-proof", "1")
        .await
        .expect("client");
    let mut listener_failure = Box::pin(runtime.listener_failure());
    let provider_endpoint = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let inventory = tokio::select! {
                failure = &mut listener_failure => panic!("provider retirement killed collaboration listeners: {failure}"),
                inventory = client.list_endpoints() => inventory.expect("inventory"),
            };
            if let Some(endpoint) = inventory.endpoints.into_iter().find(|endpoint| {
                String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local"
                    && matches!(
                        endpoint.availability,
                        EndpointAvailability::Unavailable { .. }
                    )
            }) {
                break endpoint;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("provider retirement published");
    let failure = submit_provider_create(
        &client,
        ConversationCreateRequest {
            session_kind: None,
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..collaboration_protocol::ProviderRequestedSettings::default()
            }),
            operation_id: OperationId::generate(),
            endpoint: provider_endpoint.endpoint,
            generation: Some(CodexGeneration {
                service_epoch,
                generation: 1_u64.try_into().expect("generation"),
            }),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("cwd"),
            created_by: SessionRef {
                endpoint: EndpointRef {
                    service_id: service_id.clone(),
                    endpoint_id: EndpointId::try_from("codex-local".to_owned()).expect("endpoint"),
                },
                session_id: SessionId::try_from("caller".to_owned()).expect("session"),
            }
            .into(),
            approver: SessionRef {
                endpoint: EndpointRef {
                    service_id,
                    endpoint_id: EndpointId::try_from("codex-local".to_owned()).expect("endpoint"),
                },
                session_id: SessionId::try_from("caller".to_owned()).expect("session"),
            }
            .into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },

            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await
    .expect_err("retired provider rejects admission");
    // The API's endpoint directory names the retirement, so the create is refused before any
    // provider work is submitted.
    assert!(
        matches!(
            &failure,
            collaboration_client::ConversationClientError::UnavailableEndpoint { endpoint, .. }
                if String::from(endpoint.endpoint_id.clone()) == "claude-local"
        ),
        "{failure:?}"
    );
    let surviving_client = CollaborationClient::connect(root.path(), "retirement-survivor", "1")
        .await
        .expect("a fresh API client survives provider retirement");
    let inventory = tokio::select! {
        failure = &mut listener_failure => panic!("provider retirement killed collaboration listeners: {failure}"),
        inventory = surviving_client.list_endpoints() => inventory.expect("the API remains usable"),
    };
    assert!(inventory.endpoints.iter().any(|endpoint| {
        String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local"
            && matches!(
                endpoint.availability,
                EndpointAvailability::Unavailable { .. }
            )
    }));
    drop(listener_failure);
    runtime.shutdown().await.expect("shutdown");
}
