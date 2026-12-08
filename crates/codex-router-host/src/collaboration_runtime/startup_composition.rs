//! Bind listeners, prepare service owners and start the Host runtime.
use super::message_startup::{HostMessageInventory, HostMessageStartup, start_message_services};
use super::{
    BackendPublication, BoundCollaborationApi, CancellationToken, CollaborationRuntime,
    CollaborationRuntimeInputs, EndpointId, EndpointRef, HostCollaborationInputs, JoinSet,
    NativeRelayListener, NonEmptyText, RemoteControlServerName, RouterExecutableRelation,
    SchemaDigest, SocketAddr, create_private_socket_directory, io, load_installation_peer,
    load_service_identity, new_service_uuid,
};

#[cfg(test)]
pub(crate) type BeforeProviderRetention = Box<dyn FnOnce(&CollaborationRuntime) + Send>;

impl CollaborationRuntime {
    /// Binds both private listeners before spawning tasks. No native process is started.
    pub async fn start(inputs: CollaborationRuntimeInputs) -> io::Result<Self> {
        Self::start_with_external_providers(inputs, Vec::new()).await
    }

    pub async fn start_with_external_providers(
        inputs: CollaborationRuntimeInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            inputs,
            provider_launches,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            None,
            None,
            true,
        ))
        .await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn start_isolated_fixture_without_central_auth(
        inputs: CollaborationRuntimeInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            inputs,
            provider_launches,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            None,
            None,
            false,
        ))
        .await
    }

    pub(crate) async fn start_for_host_with_router_proxy_endpoint(
        host_inputs: HostCollaborationInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
        router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        #[cfg(test)] before_retention: Option<BeforeProviderRetention>,
    ) -> io::Result<Self> {
        let composition_started_at = worker_clock.monotonic_now();
        crate::debug_readiness_timing::record_with_clock(
            "collaborationRuntimeBegin",
            composition_started_at,
            worker_clock.as_ref(),
        );
        let prepared_exposure = crate::tailscale_exposure::PreparedTailscaleExposure::prepare(
            host_inputs.remote_access,
        )
        .await?;
        let mut runtime = Box::pin(Self::start_with_optional_router_proxy_endpoint(
            host_inputs.collaboration_runtime,
            provider_launches,
            router_executable_check,
            Some(host_inputs.router_proxy_endpoint),
            prepared_exposure,
            worker_clock.clone(),
            host_inputs.message_roots,
            host_inputs.antigravity_conversations_directory,
            true,
        ))
        .await?;
        crate::debug_readiness_timing::record_with_clock(
            "collaborationRuntimeReady",
            composition_started_at,
            worker_clock.as_ref(),
        );
        #[cfg(test)]
        if let Some(before_retention) = before_retention {
            before_retention(&runtime);
        }
        let retention_started_at = worker_clock.monotonic_now();
        if let Err(error) = runtime
            .configure_provider_operation_retention(host_inputs.provider_operation_retention_days)
            .await
        {
            let cleanup = runtime.shutdown().await;
            return Err(match cleanup {
                Ok(()) => error,
                Err(cleanup) => io::Error::other(format!("{error}; startup cleanup: {cleanup}")),
            });
        }
        crate::debug_readiness_timing::record_with_clock(
            "providerRetentionConfigured",
            retention_started_at,
            worker_clock.as_ref(),
        );
        Ok(runtime)
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn start_with_test_clock(
        inputs: CollaborationRuntimeInputs,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Self::runtime_test_start_with_provider_clock(inputs, Vec::new(), worker_clock).await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn runtime_test_start_with_provider_clock(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            inputs,
            providers,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            worker_clock,
            None,
            None,
            false,
        ))
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "startup composition wires each Host-owned root explicitly"
    )]
    pub(super) async fn start_with_optional_router_proxy_endpoint(
        inputs: CollaborationRuntimeInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
        router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
        router_proxy_endpoint: Option<SocketAddr>,
        prepared_exposure: Option<crate::tailscale_exposure::PreparedTailscaleExposure>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        message_roots: Option<HostMessageStartup>,
        antigravity_conversations_directory: Option<std::path::PathBuf>,
        enforce_mcp_session_auth: bool,
    ) -> io::Result<Self> {
        let mut owner_human_id = inputs.owner_human_id.clone();
        let service_id = load_service_identity(&inputs.directory)?;
        let installation_peer = load_installation_peer(&inputs.directory)?;
        let service_epoch = new_service_uuid()?;
        let machine_identity = collaboration_contracts::MachineIdentity::new(
            service_id.clone(),
            inputs
                .remote_control_server_name
                .as_ref()
                .map(RemoteControlServerName::as_str),
        )
        .map_err(io::Error::other)?;
        let native_digest = if let Some(export) = &inputs.native_schema {
            super::schema_bundle_retention::publish_in_use_schema_bundle(
                &inputs.directory,
                export.bundle(),
            )?;
            let encoded = format!(
                "sha256:{}",
                export
                    .bundle()
                    .digest()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            );
            Some(SchemaDigest::try_from(encoded).map_err(io::Error::other)?)
        } else {
            None
        };
        let native_definitions = inputs.native_schema.as_ref().and_then(|export| {
            collaboration_mcp::NativeSchemaDefinitions::from_bundle(export.bundle())
        });
        let identity = collaboration_contracts::RouterIdentity::new(
            service_id.clone(),
            service_epoch.clone(),
            Some(installation_peer.clone()),
            machine_identity.clone(),
        )
        .map_err(io::Error::other)?;
        let endpoint_directory = collaboration_runtime::EndpointDirectory::new(service_id.clone());
        let provider_store = match switchboard_session_store::ProviderOperationStore::open(
            &inputs.directory.join("provider-operations.sqlite"),
        )
        .await
        {
            Ok(store) => {
                let store = std::sync::Arc::new(tokio::sync::Mutex::new(store));
                Some(store)
            }
            Err(_) => {
                tracing::warn!(
                    "provider operation storage unavailable; external providers remain disabled"
                );
                None
            }
        };
        let proxy_authority = prepared_exposure
            .as_ref()
            .map(|prepared| prepared.authority().clone());
        let collaboration_api =
            BoundCollaborationApi::bind(inputs.mcp_bind, proxy_authority).await?;
        let exposure_backend = collaboration_api.local_address();
        let mcp_selectors = collaboration_api.mcp_selectors();
        let mcp_tokens = std::sync::Arc::new(
            collaboration_service::SessionMcpTokenRegistry::with_stdio_token_dir(
                inputs.directory.join("mcp-tokens"),
            )?,
        );
        // Every harness gets all three endpoints until a client's configuration narrows it.
        let harness_mcp_servers =
            crate::provider_mcp_servers::HarnessMcpEndpoints::default().servers(&mcp_selectors);
        let shutdown = CancellationToken::new();
        let mut tasks = JoinSet::new();
        // The one session-log writer: its startup repair closes the earlier run's open work
        // before any session owner attaches, the approval link starts or a reader opens.
        let (session_log, session_log_task) = switchboard_session_events::SessionLogWriter::open(
            &inputs
                .directory
                .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
            std::sync::Arc::clone(&worker_clock),
            switchboard_session_events::RecordingBudget::default(),
        )
        .await
        .map_err(io::Error::other)?;
        session_log
            .run_startup_recovery()
            .await
            .map_err(io::Error::other)?;
        // The writer outlives every listener and provider session: it stops last (lifecycle).
        let session_log_lifecycle =
            super::session_log_lifecycle::SessionLogLifecycle::start(session_log_task);
        let startup = crate::provider_startup_composition::compose_provider_startup(
            provider_launches,
            std::sync::Arc::clone(&session_log),
            provider_store.clone(),
            &service_id,
            &service_epoch,
            &harness_mcp_servers,
            inputs
                .directory
                .parent()
                .map(codex_native_integration::router_scratch_root),
            Some(inputs.directory.join("hooks")),
            std::sync::Arc::clone(&mcp_tokens),
            std::sync::Arc::clone(&worker_clock),
        )
        .await?;
        let provider_face_endpoints = startup.endpoints.clone();
        let provider_retirements = startup.retirements;
        let external_provider_supervisor = startup.supervisor;
        let provider_session_hub = startup.hub;
        let provider_cache_warms = crate::provider_cache_warm::compose_provider_cache_warms(
            startup.cache_warm_endpoints,
            message_roots.is_some(),
            external_provider_supervisor.as_ref(),
            provider_store.as_ref(),
            worker_clock.clone(),
        );
        let provider_endpoints = startup
            .endpoints
            .iter()
            .map(|description| description.endpoint.clone())
            .collect();
        endpoint_directory.publish_inventory(startup.endpoints)?;
        let provider_conversations = external_provider_supervisor.as_ref().map(|supervisor| {
            supervisor.clone()
                as std::sync::Arc<dyn collaboration_contracts::ProviderConversationBackend>
        });
        let endpoint = EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: EndpointId::try_from("codex-local".to_owned())
                .map_err(io::Error::other)?,
        };
        let publication = BackendPublication::new(
            endpoint_directory.clone(),
            endpoint.clone(),
            service_epoch.clone(),
            inputs.backend_socket,
        )?;
        let native_backend = collaboration_runtime::NativeControlBackend {
            codex_home: inputs.codex_home.clone(),
            endpoint,
            gate: publication.admission_gate(),
        };
        let unmaterialized_threads =
            std::sync::Arc::new(collaboration_runtime::UnmaterializedThreadHolder::new());
        let open_scratch_scopes =
            std::sync::Arc::new(collaboration_runtime::OpenScratchScopes::new());
        let peer_registry_directory = inputs.peer_registry_directory.clone().map_or_else(
            crate::session_message_route_composition::default_peer_registry_directory,
            Ok,
        )?;
        let claude_background_jobs =
            std::sync::Arc::new(claude_code_peer_messaging::NativeClaudeJobReader::default());
        let claude_code_sessions =
            std::sync::Arc::new(claude_code_peer_messaging::ClaudeCodeSessionRegistry::new(
                peer_registry_directory.clone(),
            ));
        let message_routes =
            crate::session_message_route_composition::compose_session_message_routes(
                crate::session_message_route_composition::SessionMessageRouteInputs {
                    clock: worker_clock.clone(),
                    provider_endpoints,
                    directory: endpoint_directory.clone(),
                    native_backend: native_backend.clone(),
                    unmaterialized_threads: std::sync::Arc::clone(&unmaterialized_threads),
                    provider_supervisor: external_provider_supervisor.clone(),
                    provider_store: provider_store.clone(),
                    peer_registry_directory,
                },
            )?;
        let provider_delivery_route = message_routes.provider_route;
        let session_delivery_router = Some(message_routes.router);
        let codex_recorder = crate::codex_conversation_recording_composition::recording_for_store(
            provider_store.as_ref(),
            &inputs.directory,
            &service_id,
        )?;
        let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(32));
        let application = super::application_composition::compose_collaboration_application(
            super::application_composition::CollaborationApplicationInputs {
                identity,
                endpoint_directory: endpoint_directory.clone(),
                native_backend,
                codex_recorder: codex_recorder.clone(),
                provider_conversations,
                provider_store: provider_store.clone(),
                provider_session_hub: provider_session_hub.clone(),
                claude_code_sessions: claude_code_sessions.clone(),
                claude_background_jobs,
                clock: worker_clock.clone(),
            },
        );
        let collaboration_api =
            collaboration_api.with_service_socket(&inputs.directory.join("control.sock"))?;
        let native = NativeRelayListener::bind(
            &inputs.directory.join("codex-native.sock"),
            publication.admission_gate(),
        )?
        .with_connection_budget(std::sync::Arc::clone(&permits));
        let stored = std::sync::Arc::new(codex_acp_adapter::NativeStoredSessions::new(
            inputs.codex_home.clone(),
            String::from(service_id.clone()),
        ));
        let mut acp = collaboration_runtime::AcpChannelListener::bind(
            &inputs.directory.join("codex-acp.sock"),
            service_id.clone(),
            publication.admission_gate(),
            stored,
            unmaterialized_threads.clone(),
            crate::codex_conversation_recording_composition::adapter_recorder(codex_recorder),
            std::sync::Arc::clone(&open_scratch_scopes)
                as std::sync::Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
        )?
        .with_connection_budget(permits);
        let mut provider_app_servers = Vec::new();
        if !provider_face_endpoints.is_empty() && external_provider_supervisor.is_some() {
            owner_human_id =
                crate::owner_identity_resolution::resolve_face_owner_human_id(owner_human_id).await;
        }
        if let (Some(supervisor), Some(owner)) = (&external_provider_supervisor, &owner_human_id) {
            supervisor.set_owner_human_id(owner.clone());
        }
        if let (Some(supervisor), Some(delivery), Some(hub), Some(store)) = (
            &external_provider_supervisor,
            &provider_delivery_route,
            &provider_session_hub,
            &provider_store,
        ) {
            let commands: std::sync::Arc<dyn collaboration_contracts::SessionCommandPort> =
                std::sync::Arc::new(crate::HostSessionCommandPort::new(
                    std::sync::Arc::clone(supervisor),
                    std::sync::Arc::clone(delivery),
                    std::sync::Arc::clone(hub),
                    std::sync::Arc::clone(store),
                    std::sync::Arc::clone(&worker_clock),
                ));
            let events: std::sync::Arc<dyn collaboration_contracts::SessionEventHub> =
                std::sync::Arc::clone(hub) as _;
            let socket_directory = inputs.directory.join("router-sessions");
            if owner_human_id.is_some() {
                create_private_socket_directory(&socket_directory)?;
            }
            for description in provider_face_endpoints {
                if !supervisor.has_binding(&description.endpoint) {
                    continue;
                }
                let endpoint = message_board::SessionEndpointRef {
                    service_id: message_board::ServiceId::try_from(String::from(
                        description.endpoint.service_id.clone(),
                    ))
                    .map_err(io::Error::other)?,
                    endpoint_id: message_board::EndpointId::try_from(String::from(
                        description.endpoint.endpoint_id.clone(),
                    ))
                    .map_err(io::Error::other)?,
                };
                acp = acp.with_provider_session_backend(
                    endpoint.clone(),
                    std::sync::Arc::clone(&commands),
                    std::sync::Arc::clone(&events),
                    std::sync::Arc::clone(&worker_clock),
                );
                let Some(owner_human_id) = owner_human_id.as_ref() else {
                    continue;
                };
                let context = collaboration_runtime::RouterSessionAppServerContext::new(
                    endpoint,
                    message_board::Identity::Human {
                        human_id: owner_human_id.clone(),
                    },
                    std::sync::Arc::clone(&commands),
                    std::sync::Arc::clone(&events),
                    std::sync::Arc::new(
                        crate::provider_model_catalog_adapter::SupervisorModelCatalog::new(
                            std::sync::Arc::clone(supervisor),
                        ),
                    ),
                )
                .with_project_trust(std::sync::Arc::new(
                    codex_native_integration::CodexHomeProjectTrust::new(inputs.codex_home.clone()),
                ));
                let socket_path = socket_directory.join(format!(
                    "{}.sock",
                    String::from(description.endpoint.endpoint_id.clone())
                ));
                provider_app_servers.push(
                    collaboration_runtime::RouterSessionAppServerListener::bind(
                        &socket_path,
                        std::sync::Arc::new(context),
                    )?,
                );
            }
        }
        #[cfg(feature = "runtime-test-support")]
        let provider_test_hub = provider_session_hub.as_ref().map(std::sync::Arc::downgrade);
        let schedule_executor = super::message_startup::provider_schedule_executor(
            external_provider_supervisor.as_ref(),
            provider_delivery_route.as_ref(),
            provider_session_hub.as_ref(),
        );
        drop(provider_session_hub);
        let publication = publication.with_acp_listener()?;
        let manifest = collaboration_runtime::ManifestPublication::publish(
            &inputs.directory,
            &collaboration_protocol::ServiceManifest {
                version: collaboration_protocol::SERVICE_MANIFEST_VERSION,
                service_id: machine_identity.service_id().clone(),
                service_epoch: service_epoch.clone(),
                machine_label: machine_identity.machine_label().clone(),
                service_version: NonEmptyText::try_from(env!("CARGO_PKG_VERSION").to_owned())
                    .map_err(io::Error::other)?,
                api: collaboration_protocol::ApiSelector {
                    transport: collaboration_protocol::ApiTransport::StreamableHttpUnix,
                    path: collaboration_protocol::ApiSocketPath::ServiceSocket,
                },
                mcp: mcp_selectors,
                native_schema_digest: native_digest.clone(),
                router_proxy_endpoint,
            },
        )?;
        let message_services = start_message_services(
            message_roots,
            worker_clock.clone(),
            HostMessageInventory {
                codex_home: inputs.codex_home.clone(),
                unmaterialized_threads: unmaterialized_threads.clone(),
                native_gate: publication.admission_gate(),
                service_id: service_id.clone(),
                machine_label: machine_identity.machine_label().clone(),
                provider_store: provider_store.clone(),
                provider_supervisor: external_provider_supervisor.clone(),
                provider_cache_warms: provider_cache_warms.clone(),
                schedule_executor,
                claude_code_sessions,
                antigravity_conversations_directory,
                mcp_tokens: std::sync::Arc::clone(&mcp_tokens),
                session_log,
                approval_log_effects: session_log_lifecycle.approval_log_effects(),
            },
        )
        .await?;
        let message_system = message_services.system;
        let interactive_admission = message_services.interactive_admission;
        let application = application
            .with_messages(message_services.messages)
            .with_link_tools(message_services.link_tools)
            .with_wakes(message_services.wakes)
            .with_schedules(message_services.schedules)
            .with_keep_warm(message_services.keep_warm);
        #[cfg(any(test, feature = "test-support"))]
        if !enforce_mcp_session_auth && let Some(supervisor) = &external_provider_supervisor {
            supervisor.enable_unregistered_create_for_test();
        }
        let mcp_token_authenticator = enforce_mcp_session_auth.then(|| {
            std::sync::Arc::clone(&mcp_tokens)
                as std::sync::Arc<dyn collaboration_contracts::SessionMcpTokenAuthenticator>
        });
        let collaboration_api =
            collaboration_api.serve(&collaboration_mcp::CollaborationApiConfig {
                application,
                service_directory: inputs.directory.clone(),
                native_definitions,
                router_executable_check,
                mcp_token_authenticator,
                concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
                shutdown: shutdown.clone(),
            });
        let mut provider_retirement_tasks = JoinSet::new();
        tasks.spawn(native.run(shutdown.clone()));
        tasks.spawn(acp.run(shutdown.clone()));
        for app_server in provider_app_servers {
            tasks.spawn(app_server.run(shutdown.clone()));
        }
        if let (Some(system), Some(admission)) = (&message_system, &interactive_admission) {
            tasks.spawn(watch_interactive_bearer_reload_on_connect(
                system.status(),
                std::sync::Arc::clone(admission),
                shutdown.clone(),
            ));
        }
        for (retirement, description) in provider_retirements {
            provider_retirement_tasks.spawn(
                crate::provider_startup_composition::publish_provider_retirement(
                    retirement,
                    description,
                    endpoint_directory.clone(),
                    worker_clock.clone(),
                ),
            );
        }
        let mut runtime = Self {
            clock: worker_clock,
            message_system,
            installation_peer,
            owner_human_id,
            provider_store,
            #[cfg(feature = "runtime-test-support")]
            provider_test_hub,
            external_provider_supervisor,
            mcp_tokens,
            interactive_admission,
            provider_cache_warms,
            provider_delivery_route,
            session_delivery_router,
            provider_retention: None,
            #[cfg(test)]
            provider_retention_observation: None,
            open_scratch_scopes,
            scratch_sweep: None,
            directory: inputs.directory,
            native_digest,
            payload_cache: crate::native_schema_cache::NativeSchemaCache::default(),
            service_id,
            service_epoch,
            publication,
            shutdown,
            tasks,
            provider_retirement_tasks,
            session_log: session_log_lifecycle,
            manifest: Some(manifest),
            collaboration_api,
            tailscale_exposure: None,
        };
        if let Some(prepared) = prepared_exposure {
            match prepared
                .start(
                    exposure_backend,
                    &runtime.service_id,
                    &runtime.service_epoch,
                )
                .await
            {
                Ok(exposure) => {
                    eprintln!("Private collaboration MCP: {}", exposure.url());
                    runtime.tailscale_exposure = Some(exposure);
                }
                Err(error) => {
                    let cleanup = runtime.shutdown().await;
                    return Err(match cleanup {
                        Ok(()) => error,
                        Err(cleanup) => io::Error::other(format!(
                            "{error}; collaboration startup cleanup: {cleanup}"
                        )),
                    });
                }
            }
        }
        Ok(runtime)
    }
}

async fn watch_interactive_bearer_reload_on_connect(
    mut status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    admission: std::sync::Arc<switchboard_session_registration::InteractiveSessionAdmissionService>,
    shutdown: CancellationToken,
) -> io::Result<()> {
    let mut was_connected = false;
    loop {
        let connected = status.borrow_and_update().status
            == switchboard_message_system::MessageSystemStatus::Connected;
        if connected && !was_connected {
            super::message_startup::log_bearer_reload(admission.reload_bearers().await);
        }
        was_connected = connected;
        tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            changed = status.changed() => {
                if changed.is_err() {
                    shutdown.cancelled().await;
                    return Ok(());
                }
            }
        }
    }
}
