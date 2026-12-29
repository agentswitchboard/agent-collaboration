//! Bind listeners, prepare service owners and start the Host runtime.
use super::message_startup::{HostMessageInventory, HostMessageStartup, start_message_services};
use super::{
    BackendPublication, BoundCollaborationApi, CancellationToken, CollaborationRuntime,
    CollaborationRuntimeInputs, EndpointId, EndpointRef, HostCollaborationInputs, JoinSet,
    NativeRelayListener, NonEmptyText, RemoteControlServerName, RouterExecutableRelation,
    SchemaDigest, SocketAddr, io, load_installation_peer, load_service_identity, new_service_uuid,
};

#[cfg(test)]
pub(crate) type BeforeProviderRetention = Box<dyn FnOnce(&CollaborationRuntime) + Send>;

#[cfg(test)]
#[path = "operator_stop_test.rs"]
mod operator_stop;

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
            None,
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
            &CancellationToken::new(),
        ))
        .await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn start_isolated_fixture_without_central_auth(
        inputs: CollaborationRuntimeInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            None,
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
            &CancellationToken::new(),
        ))
        .await
    }

    pub(crate) async fn start_for_host_with_router_proxy_endpoint(
        host_inputs: HostCollaborationInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
        router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        stop_now: &CancellationToken,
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
            if host_inputs.harness_accounts_v2 {
                Some(
                    host_inputs
                        .message_roots
                        .as_ref()
                        .map(|roots| roots.router_root())
                        .or_else(|| host_inputs.collaboration_runtime.directory.parent())
                        .ok_or_else(|| io::Error::other("missing account root"))?
                        .to_owned(),
                )
            } else {
                None
            },
            host_inputs.collaboration_runtime,
            provider_launches,
            router_executable_check,
            Some(host_inputs.router_proxy_endpoint),
            prepared_exposure,
            worker_clock.clone(),
            host_inputs.message_roots,
            host_inputs.antigravity_conversations_directory,
            true,
            stop_now,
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
            let cleanup = runtime.shutdown_with_stop_now(stop_now).await;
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
    pub async fn start_with_harness_accounts(
        inputs: CollaborationRuntimeInputs,
        clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        account_root: Option<std::path::PathBuf>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            account_root,
            inputs,
            Vec::new(),
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            clock,
            None,
            None,
            false,
            &CancellationToken::new(),
        ))
        .await
    }

    /// Opt-in accounts (with `account_root`) together with real provider launches.
    #[cfg(feature = "runtime-test-support")]
    pub async fn start_with_account_providers(
        inputs: CollaborationRuntimeInputs,
        clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        account_root: Option<std::path::PathBuf>,
        providers: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            account_root,
            inputs,
            providers,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            clock,
            None,
            None,
            false,
            &CancellationToken::new(),
        ))
        .await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn wait_for_provider_retirement_for_test(&mut self) -> io::Result<()> {
        self.provider_retirement_tasks
            .join_next()
            .await
            .ok_or_else(|| io::Error::other("no provider retirement registered"))?
            .map_err(io::Error::other)?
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
            None,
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
            &CancellationToken::new(),
        ))
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "startup composition wires each Host-owned root explicitly"
    )]
    pub(super) async fn start_with_optional_router_proxy_endpoint(
        account_root: Option<std::path::PathBuf>,
        inputs: CollaborationRuntimeInputs,
        mut provider_launches: Vec<crate::ExternalProviderStartup>,
        router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
        router_proxy_endpoint: Option<SocketAddr>,
        prepared_exposure: Option<crate::tailscale_exposure::PreparedTailscaleExposure>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        message_roots: Option<HostMessageStartup>,
        antigravity_conversations_directory: Option<std::path::PathBuf>,
        enforce_mcp_session_auth: bool,
        stop_now: &CancellationToken,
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
        let exposure = prepared_exposure.zip(collaboration_api.proxied_address());
        let mcp_selectors = collaboration_api.mcp_selectors();
        let mcp_tokens = std::sync::Arc::new(
            collaboration_service::SessionMcpTokenRegistry::with_stdio_token_dir(
                inputs.directory.join("mcp-tokens"),
            )?,
        );
        // Connector tokens come from the enrollment that accounts and the message system share.
        let accounts_on = account_root.is_some() && message_roots.is_some();
        // Every harness gets every endpoint this Router serves until a client's configuration
        // narrows it.
        let harness_mcp_servers =
            crate::provider_mcp_servers::HarnessMcpEndpoints::for_accounts(accounts_on)
                .servers(|endpoint| collaboration_api.url(endpoint));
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
        let draft_journal = session_log.attach_draft_journal(
            switchboard_session_events::DraftLayoutRollout::ReplaceThenAppend,
        );
        let session_log_lifecycle = super::session_log_lifecycle::SessionLogLifecycle::start(
            session_log_task,
            draft_journal,
        );
        #[cfg(test)]
        operator_stop::hold_save_if_requested(&session_log_lifecycle, &session_log, &shutdown);
        // Accounts compose before the providers so a managed harness can start under one.
        let startup_accounts = match account_root.as_deref() {
            Some(root) => {
                #[cfg(feature = "runtime-test-support")]
                let unenrolled_fixture = if enforce_mcp_session_auth {
                    None
                } else {
                    Some((
                        String::from(service_id.clone())
                            .parse()
                            .map_err(io::Error::other)?,
                        owner_human_id
                            .as_ref()
                            .and_then(|id| id.as_str().parse().ok()),
                    ))
                };
                #[cfg(not(feature = "runtime-test-support"))]
                let unenrolled_fixture = None;
                Some(
                    super::account_startup::compose_startup_accounts(
                        super::account_startup::StartupAccountInputs {
                            root,
                            codex_home: &inputs.codex_home,
                            router: collaboration_api.router_endpoints(),
                            service_id: &service_id,
                            provider_store: provider_store.as_ref(),
                            clock: worker_clock.clone(),
                            cli: crate::provider_startup_composition::resolve_account_cli_paths(
                                &mut provider_launches,
                            )?,
                            unenrolled_fixture,
                            #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
                            account_executables: message_roots
                                .as_ref()
                                .and_then(HostMessageStartup::account_executables),
                        },
                    )
                    .await?,
                )
            }
            None => None,
        };
        let startup = crate::provider_startup_composition::compose_provider_startup(
            provider_launches,
            startup_accounts
                .as_ref()
                .map(|accounts| accounts.runtime.clone()),
            startup_accounts
                .as_ref()
                .and_then(|accounts| accounts.owner.clone()),
            std::sync::Arc::clone(&session_log),
            provider_store.clone(),
            &service_id,
            &service_epoch,
            &harness_mcp_servers,
            inputs
                .directory
                .parent()
                .map(codex_native_integration::router_scratch_root),
            std::sync::Arc::clone(&mcp_tokens),
            std::sync::Arc::clone(&worker_clock),
        )
        .await?;
        let provider_face_endpoints = startup.endpoints.clone();
        let provider_retirements = startup.retirements;
        let external_provider_supervisor = startup.supervisor;
        let provider_session_hub = startup.hub;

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
        let generations =
            collaboration_runtime::CodexGenerationSequence::new(service_epoch.clone());
        let publication = BackendPublication::new(
            endpoint_directory.clone(),
            endpoint.clone(),
            generations.clone(),
            inputs.backend_socket,
        )?;
        let native_backend = collaboration_runtime::NativeControlBackend {
            account: None,
            codex_home: inputs.codex_home.clone(),
            endpoint,
            gate: publication.admission_gate(),
        };
        let (codex_servers, managed_codex) = super::managed_codex_startup::compose(
            super::managed_codex_startup::CodexServersInputs {
                shared: native_backend,
                accounts: startup_accounts.as_ref(),
                store: provider_store.as_ref(),
                generations,
                schema: inputs.native_schema.clone(),
                directory: &inputs.directory,
                clock: worker_clock.clone(),
            },
        )?;
        use super::managed_codex_composition::{
            CodexAccess, CodexBearers, CodexCreateAdapter, RegistrationSlot,
        };
        use std::sync::Arc;
        let registration: RegistrationSlot = external_provider_supervisor
            .as_ref()
            .map_or_else(Arc::default, |supervisor| supervisor.registration_slot());
        let codex_lifecycle = enforce_mcp_session_auth.then(|| Arc::new(
            switchboard_session_registration::managed_codex_lifecycle::ManagedCodexSessionLifecycle::new(
                registration.clone(), CodexBearers(mcp_tokens.clone()), shutdown.clone(),
            ),
        ));
        if let (Some(servers), Some(lifecycle)) = (managed_codex.servers(), &codex_lifecycle) {
            servers.offer_tools(Arc::new(
                super::managed_codex_composition::RouterToolsOfCodex {
                    lifecycle: lifecycle.clone(),
                    credentials: interactive_session_token_file::ManagedSessionTokenFiles::new(
                        &inputs.directory,
                    ),
                    servers: harness_mcp_servers.clone(),
                    bridge: inputs.mcp_stdio_bridge.clone(),
                },
            ))?;
        }
        let unmaterialized_threads = Arc::new(match &codex_lifecycle {
            Some(lifecycle) => {
                collaboration_runtime::UnmaterializedThreadHolder::with_managed_access(Arc::new(
                    CodexAccess {
                        endpoint: codex_servers.shared().endpoint.clone(),
                        lifecycle: lifecycle.clone(),
                    },
                ))
            }
            None => collaboration_runtime::UnmaterializedThreadHolder::new(),
        });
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
                    codex_servers: codex_servers.clone(),
                    unmaterialized_threads: std::sync::Arc::clone(&unmaterialized_threads),
                    provider_supervisor: external_provider_supervisor.clone(),
                    provider_store: provider_store.clone(),
                    peer_registry_directory,
                },
            )?;
        let provider_delivery_route = message_routes.provider_route;
        let host_text_routes = message_routes.host_text_routes;
        let gate = account_root
            .as_ref()
            .map(|_| Arc::new(std::sync::OnceLock::new()));
        let provider_cache_warms = crate::provider_cache_warm::compose_provider_cache_warms(
            startup.cache_warm_endpoints,
            gate.clone(),
            message_roots.is_some(),
            external_provider_supervisor.as_ref(),
            provider_store.as_ref(),
            worker_clock.clone(),
        );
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
                codex_servers: codex_servers.clone(),
                registration: registration.clone(),
                managed: message_roots.is_some(),
                holder: unmaterialized_threads.clone(),
                codex_acp_path: NonEmptyText::try_from(
                    inputs
                        .directory
                        .join("codex-acp.sock")
                        .to_string_lossy()
                        .into_owned(),
                )
                .map_err(io::Error::other)?,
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
        let stored = codex_acp_adapter::NativeStoredSessions::new(
            inputs.codex_home.clone(),
            String::from(service_id.clone()),
        );
        let accounts = collaboration_runtime::AccountFolders(codex_servers.clone());
        let stored = std::sync::Arc::new(stored.with_accounts(std::sync::Arc::new(accounts)));
        let recorder =
            crate::codex_conversation_recording_composition::adapter_recorder(codex_recorder);
        let application = match codex_lifecycle {
            Some(lifecycle) => {
                application.with_codex_conversation_create(Arc::new(CodexCreateAdapter {
                    accounts: managed_codex.clone(),
                    lifecycle,
                    holder: unmaterialized_threads.clone(),
                    codex_servers: codex_servers.clone(),
                    recorder: recorder.clone(),
                    scopes: open_scratch_scopes.clone(),
                    servers: harness_mcp_servers,
                    bridge: inputs.mcp_stdio_bridge,
                    clock: worker_clock.clone(),
                }))
            }
            None => application,
        };
        let acp = collaboration_runtime::AcpChannelListener::bind(
            &inputs.directory.join("codex-acp.sock"),
            service_id.clone(),
            codex_servers.clone(),
            stored,
            unmaterialized_threads.clone(),
            recorder,
            std::sync::Arc::clone(&open_scratch_scopes)
                as std::sync::Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
        )?
        .with_connection_budget(permits);
        if !provider_face_endpoints.is_empty() && external_provider_supervisor.is_some() {
            owner_human_id =
                crate::owner_identity_resolution::resolve_face_owner_human_id(owner_human_id).await;
        }
        if let (Some(supervisor), Some(owner)) = (&external_provider_supervisor, &owner_human_id) {
            supervisor.set_owner_human_id(owner.clone());
        }
        let (acp, provider_app_servers) =
            super::provider_session_faces::bind_provider_session_faces(
                acp,
                provider_face_endpoints,
                &super::provider_session_faces::ProviderSessionFaceInputs {
                    supervisor: external_provider_supervisor.as_ref(),
                    delivery: provider_delivery_route.as_ref(),
                    hub: provider_session_hub.as_ref(),
                    store: provider_store.as_ref(),
                    owner_human_id: owner_human_id.as_ref(),
                    clock: &worker_clock,
                    service_directory: &inputs.directory,
                    codex_home: &inputs.codex_home,
                },
            )?;
        #[cfg(any(test, feature = "runtime-test-support"))]
        let provider_test_hub = provider_session_hub.as_ref().map(std::sync::Arc::downgrade);
        let schedule_executor = super::message_startup::schedule_executor(
            provider_store.as_ref(),
            external_provider_supervisor.as_ref(),
            provider_delivery_route.as_ref(),
            provider_session_hub.as_ref(),
            codex_servers.clone(),
            unmaterialized_threads.clone(),
            worker_clock.clone(),
        );
        let command_hub = provider_session_hub.clone();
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
        #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
        let connector_servers = message_roots
            .as_ref()
            .and_then(HostMessageStartup::connector_servers);
        let message_services = start_message_services(
            message_roots,
            worker_clock.clone(),
            HostMessageInventory {
                harness_accounts_v2: account_root.is_some(),
                account_runtime: startup_accounts
                    .as_ref()
                    .and_then(|accounts| Some((accounts.runtime.clone(), accounts.owner.clone()?))),
                registration: registration.clone(),
                codex_servers,
                managed_codex: managed_codex.clone(),
                unmaterialized_threads: unmaterialized_threads.clone(),
                service_id: service_id.clone(),
                machine_label: machine_identity.machine_label().clone(),
                provider_store: provider_store.clone(),
                provider_supervisor: external_provider_supervisor.clone(),
                provider_cache_warms: provider_cache_warms.clone(),
                schedule_executor,
                claude_code_sessions: claude_code_sessions.clone(),
                host_text_routes: host_text_routes.clone(),
                antigravity_conversations_directory,
                mcp_tokens: std::sync::Arc::clone(&mcp_tokens),
                session_log,
                approval_log_effects: session_log_lifecycle.approval_log_effects(),
                owner_human_id: owner_human_id.clone(),
                provider_hub: command_hub,
                provider_delivery: provider_delivery_route.clone(),
                shutdown: shutdown.clone(),
            },
            &mut tasks,
        )
        .await?;
        let harness_accounts = if let Some(accounts) = startup_accounts {
            let pins = accounts.runtime.pins.clone();
            let machine = pins.machine.clone();
            // The machine read before the providers started must be the one enrolled now.
            if enforce_mcp_session_auth
                && message_services.account_machine.as_ref() != Some(&machine)
            {
                return Err(io::Error::other(
                    "account routing requires an enrolled machine",
                ));
            }
            let bridge = crate::AccountExhaustionNoticeBridge {
                pins,
                supervisor: external_provider_supervisor.as_ref().map(Arc::downgrade),
                codex: crate::codex_app_server_notice_delivery::CodexAppServerNoticeAdapter::new(
                    host_text_routes.codex_route.clone(),
                    host_text_routes.codex_endpoint.clone(),
                    machine.clone(),
                    worker_clock.clone(),
                ),
                claude: crate::claude_peer_notice_delivery::ClaudePeerTerminals {
                    machine,
                    registry: claude_code_sessions.clone(),
                    writer: host_text_routes.claude_peer_socket.clone(),
                    clock: worker_clock.clone(),
                },
                messages: message_services.account_messages,
                credentials: message_services.account_credentials,
            };
            accounts.notices.attach(bridge)?;
            Some(accounts.runtime)
        } else {
            None
        };
        if let (Some(slot), Some(runtime)) = (gate, &harness_accounts) {
            let pin_gate: Arc<dyn crate::provider_cache_warm::WarmAccountPinGate> = runtime.clone();
            slot.set(Arc::downgrade(&pin_gate))
                .map_err(|_| io::Error::other("duplicate account gate"))?;
        }
        let session_commands = message_services.session_commands;
        let message_system = message_services.system;
        let interactive_admission = message_services.interactive_admission;
        let application = application
            .with_messages(message_services.messages)
            .with_link_tools(message_services.link_tools)
            .with_wakes(message_services.wakes)
            .with_schedules(message_services.schedules)
            .with_keep_warm(message_services.keep_warm)
            .with_approvals(message_services.approvals);
        #[cfg(any(test, feature = "test-support"))]
        if !enforce_mcp_session_auth && let Some(supervisor) = &external_provider_supervisor {
            supervisor.enable_unregistered_create_for_test();
        }
        let connectors = super::connector_relay_startup::compose(
            accounts_on,
            message_system.as_ref(),
            &registration,
            &worker_clock,
            &shutdown,
            &mut tasks,
            #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
            connector_servers,
        )?;
        let mcp_token_authenticator = enforce_mcp_session_auth.then(|| {
            std::sync::Arc::clone(&mcp_tokens)
                as std::sync::Arc<dyn collaboration_contracts::SessionMcpTokenAuthenticator>
        });
        let collaboration_api = collaboration_api.serve(
            message_services.broker,
            &mut tasks,
            &collaboration_mcp::CollaborationApiConfig {
                application,
                service_directory: inputs.directory.clone(),
                native_definitions,
                router_executable_check,
                mcp_token_authenticator,
                session_read: message_services.session_read,
                connectors,
                concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
                shutdown: shutdown.clone(),
            },
        );
        let mut provider_retirement_tasks = JoinSet::new();
        tasks.spawn(native.run(shutdown.clone()));
        tasks.spawn(acp.run(shutdown.clone()));
        for app_server in provider_app_servers {
            tasks.spawn(app_server.run(shutdown.clone()));
        }
        if let (Some(system), Some(admission)) = (&message_system, &interactive_admission) {
            tasks.spawn(
                switchboard_session_registration::run_interactive_admission_reconciler(
                    system.status(),
                    std::sync::Arc::clone(admission),
                    message_services.session_admission_push_wake,
                    worker_clock.clone(),
                    shutdown.clone(),
                ),
            );
        }
        for (retirement, endpoint) in provider_retirements {
            provider_retirement_tasks.spawn(
                crate::provider_startup_composition::publish_provider_retirement(
                    retirement,
                    endpoint,
                    endpoint_directory.clone(),
                    worker_clock.clone(),
                ),
            );
        }
        let usage_reads = harness_accounts.clone().map(|accounts| {
            let reads = tokio::spawn(async move { accounts.run_usage_reads().await });
            tokio_util::task::AbortOnDropHandle::new(reads)
        });
        let mut runtime = Self {
            managed_codex,
            usage_reads,
            harness_accounts,
            clock: worker_clock,
            message_system,
            installation_peer,
            owner_human_id,
            registration: Some(registration),
            provider_store,
            #[cfg(any(test, feature = "runtime-test-support"))]
            provider_test_hub,
            external_provider_supervisor,
            mcp_tokens,
            rex_binding: message_services.rex_binding,
            interactive_admission,
            provider_cache_warms,
            provider_delivery_route,
            session_commands,
            session_delivery_router,
            provider_retention: None,
            #[cfg(test)]
            provider_retention_observation: None,
            open_scratch_scopes,
            scratch_sweep: None,
            harness_setup: None,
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
        if let Some((prepared, backend)) = exposure {
            match prepared
                .start(backend, &runtime.service_id, &runtime.service_epoch)
                .await
            {
                Ok(exposure) => {
                    eprintln!("Private collaboration MCP: {}", exposure.url());
                    runtime.tailscale_exposure = Some(exposure);
                }
                Err(error) => {
                    let cleanup = runtime.shutdown_with_stop_now(stop_now).await;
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
