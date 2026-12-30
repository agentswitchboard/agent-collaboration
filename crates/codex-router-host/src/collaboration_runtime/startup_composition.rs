//! Bind listeners, prepare service owners and start the Host runtime.
use super::message_startup::{HostMessageInventory, HostMessageStartup, start_message_services};
use super::{
    BackendPublication, BoundCollaborationApi, CancellationToken, CollaborationRuntime,
    CollaborationRuntimeInputs, EndpointId, EndpointRef, JoinSet, NativeRelayListener,
    NonEmptyText, RemoteControlServerName, SchemaDigest, SocketAddr, io, load_installation_peer,
    load_service_identity, new_service_uuid,
};
#[cfg(test)]
#[path = "operator_stop_test.rs"]
mod operator_stop;
#[path = "provider_store_startup.rs"]
mod provider_store_startup;
#[path = "runtime_start_entrypoints.rs"]
pub(crate) mod runtime_start_entrypoints;
impl CollaborationRuntime {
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
        own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy,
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
        let native_digest = runtime_start_entrypoints::native_digest(&inputs)?;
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
        let provider_store = provider_store_startup::open_provider_store(&inputs.directory).await;
        let proxy_authority = prepared_exposure
            .as_ref()
            .map(|prepared| prepared.authority().clone());
        let collaboration_api =
            BoundCollaborationApi::bind(inputs.mcp_bind, proxy_authority).await?;
        let exposure = prepared_exposure.zip(
            collaboration_api
                .proxied_address()
                .zip(collaboration_api.proxied_readiness_proof()),
        );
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
        // Repair the log before attaching sessions, approval links and readers. Drain it last.
        let (session_log, session_log_task) = switchboard_session_events::SessionLogWriter::open(
            &inputs
                .directory
                .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
            std::sync::Arc::clone(&worker_clock),
            switchboard_session_events::RecordingBudget::default(),
        )
        .await
        .map_err(io::Error::other)?;
        let startup_repair = session_log
            .run_startup_recovery()
            .await
            .map_err(io::Error::other)?;
        let (helper_turn_notifier, helper_turn_inbox) =
            collaboration_runtime::helper_turn_notifier::HelperTurnNotifier::channel();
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
        if let Some(hub) = &provider_session_hub {
            hub.install_turn_fact_observer(std::sync::Arc::new(
                crate::helper_turn_notifier_wiring::HubTurnFactBridge(helper_turn_notifier.clone()),
            ));
        }
        let provider_endpoints = startup
            .endpoints
            .iter()
            .map(|description| description.endpoint.clone())
            .collect();
        endpoint_directory.publish_inventory(startup.endpoints)?;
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
        let codex_thread_tools = crate::codex_thread_loading::CodexThreadTools {
            servers: harness_mcp_servers,
            codex_home: inputs.codex_home.clone(),
            bridge: inputs.mcp_stdio_bridge.clone(),
        };
        let unmaterialized_threads = Arc::new(CodexAccess::holder(
            codex_lifecycle.clone(),
            codex_servers.shared().endpoint.clone(),
            codex_thread_tools.clone(),
            inputs.directory.clone(),
        ));
        let open_scratch_scopes = Arc::new(collaboration_runtime::OpenScratchScopes::new());
        let peer_registry_directory = inputs.peer_registry_directory.clone().map_or_else(
            crate::session_message_route_composition::default_peer_registry_directory,
            Ok,
        )?;
        let claude_background_jobs =
            Arc::new(claude_code_peer_messaging::NativeClaudeJobReader::default());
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
            Some(helper_turn_notifier.clone()),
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
                provider_supervisor: external_provider_supervisor.clone(),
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
        .with_connection_budget(std::sync::Arc::clone(&permits))
        .with_router_threads(std::sync::Arc::clone(&unmaterialized_threads));
        let stored = codex_acp_adapter::NativeStoredSessions::new(
            inputs.codex_home.clone(),
            String::from(service_id.clone()),
        );
        let accounts = collaboration_runtime::AccountFolders(codex_servers.clone());
        let stored = std::sync::Arc::new(stored.with_accounts(std::sync::Arc::new(accounts)));
        let recorder =
            crate::codex_conversation_recording_composition::adapter_recorder(codex_recorder);
        let codex_create_adapter = codex_lifecycle.map(|lifecycle| {
            Arc::new(CodexCreateAdapter {
                endpoint: codex_servers.shared().endpoint.clone(),
                service_directory: inputs.directory.clone(),
                lifecycle,
                holder: unmaterialized_threads.clone(),
                accounts: managed_codex.clone(),
                codex_servers: codex_servers.clone(),
                recorder: recorder.clone(),
                scopes: open_scratch_scopes.clone(),
                tools: codex_thread_tools,
                clock: worker_clock.clone(),
            })
        });
        let application = match &codex_create_adapter {
            Some(adapter) => application.with_codex_conversation_create(adapter.clone()),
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
        .with_codex_turn_observer(std::sync::Arc::new(
            crate::helper_turn_notifier_wiring::CodexPromptTurnBridge::new(
                helper_turn_notifier.clone(),
                worker_clock.clone(),
            ),
        ))
        .with_connection_budget(permits)
        .with_own_program_policy(own_program_policy.clone());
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
                    own_program_policy: &own_program_policy,
                },
            )?;
        #[cfg(any(test, feature = "runtime-test-support"))]
        let provider_test_hub = provider_session_hub.as_ref().map(std::sync::Arc::downgrade);
        let native_prompts = collaboration_runtime::NativeScheduledPromptRunner::new(
            codex_servers.clone(),
            unmaterialized_threads.clone(),
            worker_clock.clone(),
        )
        .with_helper_turn_notifier(helper_turn_notifier.clone());
        let schedule_executor = super::message_startup::schedule_executor(
            provider_store.as_ref(),
            external_provider_supervisor.as_ref(),
            provider_delivery_route.as_ref(),
            provider_session_hub.as_ref(),
            native_prompts.clone(),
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
                codex_create_adapter,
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
                native_prompts,
                claude_code_sessions: claude_code_sessions.clone(),
                host_text_routes: host_text_routes.clone(),
                antigravity_conversations_directory,
                mcp_tokens: std::sync::Arc::clone(&mcp_tokens),
                session_log,
                approval_log_effects: session_log_lifecycle.approval_log_effects(),
                owner_human_id: owner_human_id.clone(),
                provider_hub: command_hub,
                provider_delivery: provider_delivery_route.clone(),
                helper_turn_notifier,
                helper_turn_inbox,
                repaired_turns: startup_repair.closed_turns,
                shutdown: shutdown.clone(),
            },
            &mut tasks,
        )
        .await?;
        let account_owner = startup_accounts
            .as_ref()
            .and_then(|accounts| accounts.owner.clone());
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
                accounts: Arc::downgrade(&accounts.runtime),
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
            crate::local_caller_descent::local_callers(worker_clock.clone()),
        );
        let mut provider_retirement_tasks = JoinSet::new();
        if let Some(terminal) = message_services.terminal_warm {
            tasks.spawn(terminal.run(shutdown.clone()));
        }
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
            account_owner,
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
            helper_turn_notifier: message_services.helper_turn_notifier,
            helper_turn_notifier_task: message_services.helper_turn_task,
            restart_recovery_task: message_services.restart_recovery.map(tokio::spawn),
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
        if let Some((prepared, (backend, readiness_proof))) = exposure {
            match prepared
                .start(
                    backend,
                    &readiness_proof,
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
