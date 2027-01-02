use std::{future::Future, io, path::PathBuf, pin::Pin, sync::Arc};

use super::session_read_composition::{
    SessionReadHostFacts, SessionReadInputs, compose_session_read,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_runtime::provider_cache_warm::TerminalClaudeWarmCoordinator;
use collaboration_service::collaboration_application::message_operations::{
    AdmittedInboxReader, MessageCallerAdmission, MessageSessionDirectory, MessageSessionPresence,
    V0MessageAdmission,
};
use collaboration_service::collaboration_application::{
    approval_operations::ApprovalOperations, keep_warm_operations::KeepWarmOperations,
    link_tool_operations::LinkToolOperations, message_operations::MessageOperations,
    schedule_operations::ScheduleOperations, wake_operations::WakeOperations,
};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, MessageOperationFuture, SessionId,
};
use switchboard_message_custody::recipient_sessions::{
    CombinedRecipientSessionDirectory, RECIPIENT_LOOKUP_BUDGET, RecipientSessionAnswer,
    RecipientSessionDirectory, RecipientSessionSources,
};
use switchboard_message_system::{
    CustodyEventLog, MessageFront, MessageRoots, MessageSystem, MessageSystemEvents,
    approval_tool_port::ApprovalCoordinator,
    keep_warm_tool_port::{KeepWarmCoordinator, KeepWarmRuntimePolicyClient},
    schedule_run_port::ScheduleRunExecutionPort,
    schedule_tool_port::ScheduleCoordinator,
    wake_tool_port::WakeCoordinator,
};
use switchboard_session_registration::{
    ApprovalSessionRecord, InteractiveSessionAdmissionService, SessionAdmissionPushWake,
    WakeSessionProof,
};

#[path = "remote_harness_composition.rs"]
mod remote_harness_composition;

pub(super) struct HostMessageInventory {
    pub(super) native_prompts: collaboration_runtime::NativeScheduledPromptRunner,
    pub(super) codex_create_adapter:
        Option<Arc<super::managed_codex_composition::CodexCreateAdapter>>,
    pub(super) harness_accounts_v2: bool,
    pub(super) proxy_claude: bool,
    pub(super) codex_home: PathBuf,
    pub(super) registration: super::managed_codex_composition::RegistrationSlot,
    pub(super) unmaterialized_threads: Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    pub(super) native_gate: collaboration_runtime::NativeGenerationGate,
    pub(super) service_id: collaboration_protocol::UuidIdentity,
    pub(super) machine_label: collaboration_protocol::MachineLabel,
    pub(super) provider_store:
        Option<Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>>,
    pub(super) schedule_executor: Arc<dyn ScheduleRunExecutionPort>,
    pub(super) provider_supervisor: Option<Arc<crate::ExternalProviderSupervisor>>,
    pub(super) provider_cache_warms: Vec<Arc<crate::provider_cache_warm::ProviderCacheWarm>>,
    pub(super) claude_code_sessions: Arc<claude_code_peer_messaging::ClaudeCodeSessionRegistry>,
    pub(super) host_text_routes: crate::host_push_delivery::HostTextRoutes,
    pub(super) antigravity_conversations_directory: Option<PathBuf>,
    pub(super) codex_bearers: Arc<collaboration_service::CodexSessionBearerCustody>,
    pub(super) mcp_tokens: Arc<collaboration_service::SessionMcpTokenRegistry>,
    /// The Router's one session-log writer, shared with provider startup.
    pub(super) session_log: Arc<switchboard_session_events::SessionLogWriter>,
    /// The owner of approval custody's log effects, drained before the writer stops.
    pub(super) approval_log_effects: super::approval_startup::ApprovalLogEffects,
    /// The resolved owner the session read tools answer saved loads for.
    pub(super) owner_human_id: Option<message_board::HumanId>,
    /// The hub every provider session publishes to; the command owner asks it for places.
    pub(super) provider_hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
    pub(super) provider_delivery: Option<Arc<crate::ProviderAcpDeliveryRoute>>,
    /// Non-blocking handle and inbox for helper turn-ended notices (T-0286).
    pub(super) helper_turn_notifier:
        collaboration_runtime::helper_turn_notifier::HelperTurnNotifier,
    pub(super) helper_turn_inbox:
        collaboration_runtime::helper_turn_notifier::HelperTurnNotifierInbox,
    /// Open turns closed by startup repair before any session owner attached.
    pub(super) repaired_turns: Vec<switchboard_session_events::RepairedTurn>,
    /// Stops the command owner's title publisher and turn-end watches.
    pub(super) shutdown: tokio_util::sync::CancellationToken,
}

/// The services `start_message_services` composes for the collaboration application.
#[derive(Default)]
pub(super) struct HostMessageServices {
    pub(super) account_machine: Option<workspace_ids::MachineId>,
    pub(super) account_credentials: crate::external_provider_supervisor::NoticeCredentials,
    pub(super) account_messages:
        Option<crate::account_exhaustion_notice_bridge::MessageUnitExhaustionDelivery>,
    pub(super) helper_turn_notifier:
        Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
    pub(super) terminal_warm: Option<TerminalClaudeWarmCoordinator>,
    pub(super) restart_recovery: Option<futures_util::future::BoxFuture<'static, ()>>,
    pub(super) helper_turn_task: Option<tokio::task::JoinHandle<()>>,
    pub(super) rex_binding: Option<crate::rex_composition::RexHostBinding>,
    pub(super) broker: Option<super::broker_composition::BrokerServing>,
    pub(super) system: Option<MessageSystem>,
    pub(super) messages: MessageOperations,
    pub(super) link_tools: LinkToolOperations,
    pub(super) wakes: WakeOperations,
    pub(super) schedules: ScheduleOperations,
    pub(super) keep_warm: KeepWarmOperations,
    pub(super) approvals: ApprovalOperations,
    pub(super) interactive_admission: Option<Arc<InteractiveSessionAdmissionService>>,
    pub(super) session_admission_push_wake: Option<Arc<SessionAdmissionPushWake>>,
    /// The session read tools, when this Mac is enrolled at Host start (`mac-cutover/DEL-15`).
    pub(super) session_read: Option<collaboration_mcp::SessionReadServing>,
    /// The command owner beside them, when managed providers run (`session-stream/DEL-15`).
    pub(super) session_commands: Option<super::session_command_composition::SessionCommandRuntime>,
}

pub(super) use crate::provider_schedule_delivery::schedule_executor;

pub(super) async fn start_message_services(
    startup: Option<HostMessageStartup>,
    clock: Arc<dyn RuntimeClock>,
    inventories: HostMessageInventory,
) -> io::Result<HostMessageServices> {
    use crate::recipient_session_inventory::{
        AdmittedInteractiveSessionInventory, AntigravityCliSessionInventory,
        ClaudeTerminalSessionInventory, CodexSessionInventory, ManagedProviderSessionInventory,
    };
    let Some(startup) = startup else {
        return Ok(HostMessageServices::default());
    };
    let antigravity_directory = inventories
        .antigravity_conversations_directory
        .map_or_else(
            crate::recipient_antigravity_inventory::default_antigravity_conversations_directory,
            Ok,
        )?;
    let service_id = inventories.service_id.clone();
    let events = Arc::new(CustodyEventLog);
    let provider_store_for_warm = inventories.provider_store.clone();
    let claude_sessions_for_push = Arc::clone(&inventories.claude_code_sessions);
    let interactive_sessions = Arc::new(std::sync::OnceLock::new());
    let directory = Arc::new(
        CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(CodexSessionInventory::new(
                inventories.codex_home.clone(),
                inventories.unmaterialized_threads.clone(),
                inventories.native_gate,
            )),
            managed_providers: Arc::new(
                ManagedProviderSessionInventory::new(
                    inventories.service_id,
                    inventories.provider_store,
                    inventories.provider_supervisor.clone(),
                )
                .map_err(io::Error::other)?,
            ),
            claude_terminal: Arc::new(ClaudeTerminalSessionInventory::new(
                inventories.claude_code_sessions,
                clock.clone(),
                events.clone(),
            )),
            antigravity_cli: Arc::new(AntigravityCliSessionInventory::new(antigravity_directory)),
        })
        .with_admitted_interactive_sessions(Arc::new(
            AdmittedInteractiveSessionInventory::new(Arc::downgrade(&interactive_sessions)),
        )),
    );
    let registration = Arc::downgrade(&inventories.registration);
    let proof = provider_store_for_warm
        .as_ref()
        .map(|_| WakeSessionProof::new(registration.clone()))
        .unwrap_or_default();
    let terminal_proof = WakeSessionProof::default()
        .with_interactive_sessions(Arc::downgrade(&interactive_sessions));
    let proof_provider =
        Arc::new(proof.with_interactive_sessions(Arc::downgrade(&interactive_sessions)));
    let effects = inventories
        .approval_log_effects
        .clone()
        .with_live_hub(inventories.provider_hub.clone());
    let composed_approvals = inventories
        .provider_supervisor
        .as_ref()
        .map(|supervisor| supervisor.approval_session_record())
        .or_else(|| {
            provider_store_for_warm
                .as_ref()
                .map(|_| ApprovalSessionRecord::new(registration))
        })
        .map(|record| {
            super::approval_startup::compose_approval_core(
                clock.clone(),
                record,
                inventories.session_log.clone(),
                effects,
            )
        });
    // The machine link's ticket authority feed drives the session read release barrier
    // (`sessions/DEL-23`): fenced until Central's feed is ready, cut on every loss.
    let key_custody = startup.session_key_custody();
    let session_read_facts = startup.session_read_facts.clone();
    let router_root = startup.router_root().to_owned();
    interactive_session_token_file::verify_private_router_root(&router_root)
        .map_err(io::Error::other)?;
    let credentials_store = Arc::new(tokio::sync::Mutex::new(
        switchboard_credentials_store::CredentialsStore::open_in_directory_with_clock(
            &router_root,
            clock.as_ref(),
        )
        .await
        .map_err(io::Error::other)?,
    ));
    let enrollment = super::session_read_composition::enrolled_machine(&credentials_store).await;
    let broker = match &enrollment {
        Some(active)
            if session_read_facts.is_some()
                && provider_store_for_warm.is_some()
                && inventories.owner_human_id.is_some() =>
        {
            super::broker_composition::bind_broker(&router_root, active, &service_id, clock.clone())
                .await?
        }
        _ => None,
    };
    let mut gate = switchboard_ticket_authority::TicketAuthorityGate::new(
        Arc::new(switchboard_session_read_service::RevocationGate::new(
            clock.clone(),
        )),
        clock.clone(),
    );
    if let Some(bound) = &broker {
        gate = gate.with_observer(bound.authority.clone());
    }
    let ticket_authority = Arc::new(gate);
    let session_admission_push_wake = Arc::new(SessionAdmissionPushWake::default());
    let mut events = MessageSystemEvents::new(events, ticket_authority.clone())
        .with_request_session_proofs(proof_provider.clone())
        .with_schedule_run_executor(inventories.schedule_executor)
        .with_session_admission_approved(session_admission_push_wake.clone());
    if let Some(bound) = &broker {
        events = events.with_outbox_store(bound.store.clone());
    }
    if let Some(approvals) = &composed_approvals {
        let endpoint = collaboration_protocol::EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: "codex-local"
                .to_owned()
                .try_into()
                .map_err(io::Error::other)?,
        };
        let legacy = inventories.unmaterialized_threads.approvals();
        if let Some(supervisor) = &inventories.provider_supervisor {
            let supervisor = Arc::downgrade(supervisor);
            let target = endpoint.clone();
            legacy
                .set_supervisor_owned_guard(Arc::new(move |id| {
                    supervisor
                        .upgrade()
                        .is_some_and(|s| s.has_live_owner(&target, id))
                }))
                .map_err(io::Error::other)?;
        }
        legacy
            .attach(endpoint, approvals.codex_attachment.clone())
            .map_err(io::Error::other)?;
        events = events.with_approval_link(approvals.link_bridge.clone());
    }
    // The notice port reads the credentials store
    // through this slot and answers `Failed` (Central re-offers) until it is installed.
    let notice_credentials: crate::external_provider_supervisor::NoticeCredentials = Arc::default();
    let enrolled_machine = enrollment.as_ref().map(|active| active.machine.clone());
    let rex_binding = crate::rex_composition::compose_rex(
        &router_root,
        enrolled_machine.as_ref(),
        Arc::downgrade(&interactive_sessions),
        &credentials_store,
        claude_sessions_for_push.clone(),
        clock.clone(),
        inventories.shutdown.clone(),
    )?;
    if let (Some(route), Some(binding)) = (&inventories.provider_delivery, &rex_binding) {
        route
            .ownership
            .terminal
            .set((
                binding.machine.clone(),
                Arc::new(crate::live_session_ownership_check::RexTerminal(
                    binding.registrar.services.clone(),
                )),
            ))
            .map_err(|_| io::Error::other("terminal ownership already installed"))?;
    }
    let fallback = rex_binding
        .as_ref()
        .and_then(|binding| binding.fallback.clone());
    if inventories.provider_supervisor.is_some() || inventories.codex_create_adapter.is_some() {
        use codex_acp_adapter::UnmaterializedBindingStore as _;
        let harness = remote_harness_composition::HostRemoteHarness {
            supervisor: inventories.provider_supervisor.clone(),
            ownership: inventories
                .provider_delivery
                .as_ref()
                .map(|route| route.ownership_check()),
            store: provider_store_for_warm.clone(),
            native: inventories.native_prompts,
            codex: inventories.codex_create_adapter.clone(),
            release: Box::new(super::managed_codex_composition::codex_release(
                &inventories.unmaterialized_threads,
            )),
            retire: Box::new(super::managed_codex_composition::codex_retirement(
                &inventories.unmaterialized_threads,
                &inventories.codex_bearers,
            )),
        };
        use switchboard_session_registration::remote_session_runtime::RemoteSessionRuntime;
        let operations = RemoteSessionRuntime::new(
            inventories.registration.clone(),
            Arc::new(harness),
            inventories.unmaterialized_threads.host_tasks(),
            inventories.shutdown.clone(),
        )
        .with_reply_log(Arc::new(
            remote_harness_composition::SessionLogRemoteReplyPort(inventories.session_log.clone()),
        ));
        let codex = inventories.codex_create_adapter.map(|adapter| {
            let endpoint = adapter.endpoint.clone();
            let run: switchboard_session_registration::RunAdmittedRemoteCreate =
                Arc::new(move |admitted| {
                    let adapter = adapter.clone();
                    Box::pin(async move { adapter.create_admitted(admitted).await })
                });
            (endpoint, run)
        });
        events = events.with_remote_create_executor(
            crate::ExternalProviderSupervisor::compose_remote_create_executor(
                inventories.provider_supervisor.clone(),
                codex,
                inventories.registration.clone(),
                Some(Arc::new(operations)),
            ),
        );
    }
    // Notices and wakes reach Codex threads and Claude Code terminals whether or not
    // managed providers run; a managed ACP owner, when there is one, is asked first.
    let push = Arc::new(crate::host_push_delivery::HostPushDelivery {
        credentials: notice_credentials.clone(),
        endpoints: Arc::new(AdmittedInteractiveSessionInventory::new(Arc::downgrade(
            &interactive_sessions,
        ))),
        rex: rex_binding
            .as_ref()
            .map(|binding| binding.registrar.services.clone()),
        fallback: fallback.clone(),
        provider_supervisor: inventories.provider_supervisor.clone(),
        provider_store: provider_store_for_warm.as_ref().map(Arc::downgrade),
        ownership: inventories
            .provider_delivery
            .as_ref()
            .map(|route| route.ownership_check()),
        routes: inventories.host_text_routes,
        claude_sessions: claude_sessions_for_push.clone(),
        machine_label: inventories.machine_label,
        proof_provider: proof_provider.clone(),
        directory: directory.clone(),
        clock: clock.clone(),
        helper_turn_notifier: Some(inventories.helper_turn_notifier.clone()),
    });
    events = events.with_approval_notice_delivery(Arc::new(
        crate::composite_approval_notice_delivery::CompositeApprovalNoticeDeliveryPort::new(
            enrolled_machine.clone(),
            notice_credentials.clone(),
            push.clone(),
        ),
    ));
    let wake_push = Arc::clone(&push);
    events = events
        .with_managed_notice(move |machine| push.notice_port(machine))
        .with_wake_delivery(move |machine| wake_push.wake_port(machine));
    use crate::restart_interrupted_resumer::prepare_restart_evidence;
    let repaired = &inventories.repaired_turns;
    let store = provider_store_for_warm.as_ref();
    let log = &inventories.session_log;
    let evidence = prepare_restart_evidence(&router_root, repaired, store, Some(log)).await;
    let restart_recovery = evidence.and_then(|prepared| {
        Some(prepared.into_recovery_task(
            Arc::downgrade(inventories.provider_supervisor.as_ref()?),
            Arc::downgrade(store?),
            inventories.provider_delivery.as_ref()?.ownership_check(),
            inventories.provider_hub.clone(),
            Some(Arc::clone(log)),
            inventories.shutdown.clone(),
        ))
    });
    let system = startup
        .start(clock.clone(), directory.clone(), events)
        .await;
    let _notice_store_installed = notice_credentials.set(Arc::clone(&credentials_store));
    let command_providers = inventories.provider_hub.and_then(|hub| {
        Some(super::session_command_composition::CommandProviders {
            accounts: Some(
                switchboard_session_command_service::AccountSwitchRuntime::new(
                    router_root.clone(),
                    inventories.codex_home.clone(),
                    inventories.proxy_claude,
                    provider_store_for_warm.clone()?,
                )
                .with_hub(hub.clone()),
            ),
            supervisor: inventories.provider_supervisor.clone()?,
            hub,
            delivery: inventories.provider_delivery.clone()?,
            store: provider_store_for_warm.clone()?,
        })
    });
    let (session_read, session_commands, broker) = match compose_session_read(SessionReadInputs {
        registrations: system.central_calls().subscribe_registered_link(),
        enrollment,
        facts: session_read_facts,
        ticket_authority,
        session_log: Arc::clone(log),
        provider_store: provider_store_for_warm.clone(),
        credentials: Arc::clone(&credentials_store),
        supervisor: inventories.provider_supervisor.clone(),
        owner_human_id: inventories.owner_human_id.clone(),
        clock: clock.clone(),
        command_providers,
        shutdown: inventories.shutdown.clone(),
    })
    .await
    {
        Some(serving) => (
            Some(serving.read),
            serving.commands,
            broker.map(|bound| super::broker_composition::BrokerServing {
                bound,
                directory: serving.directory,
            }),
        ),
        None => (None, None, None),
    };
    let headers = Arc::new(crate::session_authority_adapters::SessionLogHeaderAdapter(
        log.clone(),
    ));
    let _installed = interactive_sessions.set(
        switchboard_session_registration::InteractiveSessionCredentials::new(
            system.central_calls(),
            key_custody.clone(),
            Arc::clone(&credentials_store),
            provider_store_for_warm.clone(),
            clock.clone(),
        )
        .with_session_header_recorder(headers.clone()),
    );
    let interactive_admission = Arc::new(
        InteractiveSessionAdmissionService::new(
            interactive_sessions,
            Arc::new(crate::HostInteractiveSessionBearers::new(
                inventories.mcp_tokens.clone(),
                router_root.clone(),
            )),
            service_id.clone(),
            tokio_util::sync::CancellationToken::new(),
        )
        .with_workspace_preferences(crate::router_settings::workspace_preferences(&router_root))
        .with_pending_admission_store(&router_root),
    );
    log_bearer_reload(interactive_admission.reload_bearers().await);
    let release_codex =
        super::managed_codex_composition::codex_release(&inventories.unmaterialized_threads);
    let close_codex = super::managed_codex_composition::codex_retirement(
        &inventories.unmaterialized_threads,
        &inventories.codex_bearers,
    );
    if let Some(supervisor) = &inventories.provider_supervisor {
        supervisor.require_central_start_authority(
            provider_store_for_warm
                .clone()
                .ok_or_else(|| io::Error::other("provider registration requires a store"))?,
            system.central_calls(),
            key_custody,
            credentials_store,
            &router_root,
        );
        if let Some(approvals) = composed_approvals {
            supervisor.attach_approval_custody(
                crate::external_provider_supervisor::harness_connection::HostApprovalAttachment {
                    acp: approvals.acp_attachment,
                    codex: Some(approvals.codex_harness),
                    claude_sdk: Some(approvals.claude_sdk_attachment),
                },
                approvals.session_binding_port,
                approvals.owner_values,
            );
        }
        supervisor
            .start_registration_with_codex(system.status(), close_codex, release_codex)
            .await;
    } else if let Some(store) = &provider_store_for_warm {
        use codex_acp_adapter::UnmaterializedBindingStore as _;
        let registrar = inventories.registration.get_or_init(|| {
            switchboard_session_registration::ProviderSessionRegistration::new(
                system.central_calls(),
                key_custody,
                store.clone(),
                credentials_store,
                clock.clone(),
                Some(crate::router_settings::workspace_preferences(&router_root)),
            )
            .with_session_header_recorder(headers)
        });
        if let Err(error) = registrar
            .start_reconciliation_with_closes(
                system.status(),
                inventories.shutdown.clone(),
                &inventories.unmaterialized_threads.host_tasks(),
                |error| tracing::warn!(?error, "Codex registration snapshot retry failed"),
                move |session| {
                    close_codex(&session);
                    std::future::ready(())
                },
                move |session| {
                    release_codex(&session);
                    std::future::ready(())
                },
                |_| std::future::ready(()),
            )
            .await
        {
            tracing::warn!(?error, "Codex registration startup scan will retry");
        }
    }
    let front = system.front();
    let (helper_turn_notifier, helper_turn_task) = match provider_store_for_warm.as_ref() {
        Some(store) => {
            crate::helper_turn_notifier_wiring::feed_repaired_turns(
                &inventories.helper_turn_notifier,
                repaired,
            );
            let ports = Arc::new(
                crate::helper_turn_notifier_wiring::HostHelperTurnNoticePorts::new(
                    Arc::downgrade(store),
                    service_id.clone(),
                    front.clone(),
                    notice_credentials.clone(),
                    inventories.session_log,
                    inventories.helper_turn_notifier.stop_waiting_token(),
                )
                .with_registration(Arc::downgrade(&inventories.registration)),
            );
            let task = tokio::spawn(inventories.helper_turn_inbox.into_task(ports).run());
            (Some(inventories.helper_turn_notifier), Some(task))
        }
        None => (None, None),
    };
    let admission = v0_message_admission(front.clone(), directory, clock.clone());
    let calls = system.central_calls();
    let wake = WakeCoordinator::new(calls.clone(), proof_provider.clone(), clock.clone());
    let schedule = ScheduleCoordinator::new(calls.clone(), proof_provider.clone(), clock.clone());
    let approval = ApprovalCoordinator::new(calls.clone(), proof_provider.clone(), clock.clone())
        .with_fallback_nudge(fallback);
    let warm_hooks: Vec<_> = inventories
        .provider_cache_warms
        .iter()
        .map(Arc::downgrade)
        .collect();
    // Every runtime shares one ledger (see `compose_provider_cache_warms`), so a
    // session's self-toggle names the model its owner confirmed.
    let toggle_models = inventories
        .provider_cache_warms
        .first()
        .map(|warm| warm.model_ledger())
        .unwrap_or_default();
    let keep_warm = KeepWarmCoordinator::new(calls, proof_provider.clone(), clock.clone())
        .with_session_lookup(proof_provider)
        .with_change_hook(Arc::new(move |notice| {
            for weak in &warm_hooks {
                if let Some(warm) = weak.upgrade() {
                    warm.notify_policy_changed(notice);
                }
            }
        }))
        .with_session_model_source(Arc::new(move |caller| {
            toggle_models
                .model_for_local_session(caller.address().session_id.as_str())
                .as_ref()
                .and_then(crate::provider_cache_warm::wire_model)
        }));
    let resolver = Arc::new(
        crate::provider_cache_warm::CentralKeepWarmPolicyResolver::new(
            KeepWarmRuntimePolicyClient::new(system.central_calls()),
            provider_store_for_warm
                .as_ref()
                .map(Arc::downgrade)
                .unwrap_or_default(),
        ),
    );
    for warm in &inventories.provider_cache_warms {
        warm.install_policy_resolver(resolver.clone());
    }
    let terminal = crate::provider_cache_warm::terminal_coordinator(
        claude_sessions_for_push,
        clock.clone(),
        resolver,
        terminal_proof,
    );

    Ok(HostMessageServices {
        terminal_warm: Some(terminal),
        account_machine: enrolled_machine,
        account_credentials: notice_credentials,
        account_messages: inventories.harness_accounts_v2.then(|| {
            crate::account_exhaustion_notice_bridge::MessageUnitExhaustionDelivery::new(
                admission.clone(),
                Arc::new(front.clone()),
            )
        }),
        helper_turn_notifier,
        helper_turn_task,
        restart_recovery,
        broker,
        system: Some(system),
        messages: MessageOperations::new(admission.clone(), Arc::new(front.clone()), clock.clone()),
        link_tools: LinkToolOperations::new(admission.clone(), Arc::new(front), clock.clone()),
        wakes: WakeOperations::new(admission.clone(), Arc::new(wake), clock.clone()),
        schedules: ScheduleOperations::new(admission.clone(), Arc::new(schedule), clock.clone()),
        approvals: ApprovalOperations::new(admission.clone(), Arc::new(approval), clock),
        keep_warm: KeepWarmOperations::new(admission, Arc::new(keep_warm)),
        rex_binding,
        interactive_admission: Some(interactive_admission),
        session_admission_push_wake: Some(session_admission_push_wake),
        session_read,
        session_commands,
    })
}

#[path = "bearer_reload.rs"]
mod bearer_reload;
pub(super) use bearer_reload::log_bearer_reload;
#[path = "message_start_inputs.rs"]
mod message_start_inputs;
pub(crate) use message_start_inputs::HostMessageStartup;
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
pub use message_start_inputs::HostMessageSystemFixture;
#[path = "message_caller_admission.rs"]
mod message_caller_admission;
pub(super) use message_caller_admission::v0_message_admission;
#[cfg(test)]
pub(crate) use message_caller_admission::v0_message_admission_for_test;
