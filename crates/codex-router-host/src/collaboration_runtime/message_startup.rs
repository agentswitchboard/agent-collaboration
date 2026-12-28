use std::{future::Future, io, path::PathBuf, pin::Pin, sync::Arc};

use super::session_read_composition::{
    SessionReadHostFacts, SessionReadInputs, compose_session_read,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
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
use switchboard_message_custody::{
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    recipient_sessions::{
        CombinedRecipientSessionDirectory, RECIPIENT_LOOKUP_BUDGET, RecipientSessionAnswer,
        RecipientSessionDirectory, RecipientSessionSources,
    },
};
use switchboard_message_system::approval_tool_port::ApprovalCoordinator;
use switchboard_message_system::keep_warm_tool_port::{
    KeepWarmCoordinator, KeepWarmRuntimePolicyClient,
};
use switchboard_message_system::wake_tool_port::WakeCoordinator;
use switchboard_message_system::{MessageFront, MessageRoots, MessageSystem, MessageSystemEvents};
use switchboard_message_system::{
    schedule_run_port::ScheduleRunExecutionPort, schedule_tool_port::ScheduleCoordinator,
};
use switchboard_session_registration::{
    InteractiveSessionAdmissionService, SessionAdmissionPushWake,
};

pub(super) struct HostMessageInventory {
    pub(super) harness_accounts_v2: bool,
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

pub(super) struct ScheduleExecutorInputs<'a> {
    pub(super) store:
        Option<&'a Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>>,
    pub(super) supervisor: Option<&'a Arc<crate::ExternalProviderSupervisor>>,
    pub(super) route: Option<&'a Arc<crate::ProviderAcpDeliveryRoute>>,
    pub(super) hub: Option<&'a Arc<switchboard_session_events::ProviderSessionEventHub>>,
    pub(super) backend: collaboration_runtime::NativeControlBackend,
    pub(super) holder: Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    pub(super) clock: Arc<dyn RuntimeClock>,
    pub(super) helper_turn_notifier:
        collaboration_runtime::helper_turn_notifier::HelperTurnNotifier,
}

pub(super) fn schedule_executor(
    inputs: ScheduleExecutorInputs<'_>,
) -> Arc<dyn ScheduleRunExecutionPort> {
    use crate::provider_schedule_delivery::{managed_schedule_runner, schedule_execution_port};
    let ScheduleExecutorInputs {
        store,
        supervisor,
        route,
        hub,
        backend,
        holder,
        clock,
        helper_turn_notifier,
    } = inputs;
    let managed =
        supervisor
            .zip(route)
            .zip(hub)
            .zip(store)
            .map(|(((owner, route), hub), store)| {
                let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(
                    store.clone(),
                ));
                let events = Arc::new(collaboration_service::JoinedSessionEventHub::new(
                    hub.clone(),
                    shared,
                ));
                managed_schedule_runner(
                    owner.clone(),
                    route.ownership_check(),
                    events,
                    store.clone(),
                )
            });
    schedule_execution_port(
        managed,
        collaboration_runtime::NativeScheduledPromptRunner::new(backend, holder, clock)
            .with_helper_turn_notifier(helper_turn_notifier),
    )
}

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
    let events = Arc::new(HostCustodyEvents);
    let provider_store_for_warm = inventories.provider_store.clone();
    let claude_sessions_for_push = Arc::clone(&inventories.claude_code_sessions);
    let interactive_sessions = Arc::new(std::sync::OnceLock::new());
    let directory = Arc::new(
        CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(CodexSessionInventory::new(
                inventories.codex_home,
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
    let proof_provider = Arc::new(
        provider_store_for_warm
            .as_ref()
            .map_or_else(
                switchboard_session_registration::WakeSessionProof::default,
                |_| {
                    switchboard_session_registration::WakeSessionProof::new(Arc::downgrade(
                        &inventories.registration,
                    ))
                },
            )
            .with_interactive_sessions(Arc::downgrade(&interactive_sessions)),
    );
    let composed_approvals = inventories.provider_supervisor.as_ref().map(|supervisor| {
        super::approval_startup::compose_approval_core(
            clock.clone(),
            supervisor.approval_session_record(),
            Arc::clone(&inventories.session_log),
            inventories.approval_log_effects.clone(),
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
    let fallback = rex_binding
        .as_ref()
        .and_then(|binding| binding.fallback.clone());
    if let Some(supervisor) = &inventories.provider_supervisor {
        events = events.with_remote_create_executor(supervisor.remote_create_executor());
    }
    // Notices and wakes reach Codex threads and Claude Code terminals whether or not
    // managed providers run; a managed ACP owner, when there is one, is asked first.
    let push = Arc::new(crate::host_push_delivery::HostPushDelivery {
        credentials: notice_credentials.clone(),
        endpoints: Arc::new(AdmittedInteractiveSessionInventory::new(Arc::downgrade(
            &interactive_sessions,
        ))),
        fallback: fallback.clone(),
        provider_supervisor: inventories.provider_supervisor.clone(),
        provider_store: provider_store_for_warm.as_ref().map(Arc::downgrade),
        ownership: inventories
            .provider_delivery
            .as_ref()
            .map(|route| route.ownership_check()),
        routes: inventories.host_text_routes,
        claude_sessions: claude_sessions_for_push,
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
    let system = startup
        .start(clock.clone(), directory.clone(), events)
        .await;
    let _notice_store_installed = notice_credentials.set(Arc::clone(&credentials_store));
    let command_providers = inventories.provider_hub.and_then(|hub| {
        Some(super::session_command_composition::CommandProviders {
            supervisor: inventories.provider_supervisor.clone()?,
            hub,
            delivery: inventories.provider_delivery?,
            store: provider_store_for_warm.clone()?,
        })
    });
    let (session_read, session_commands, broker) = match compose_session_read(SessionReadInputs {
        enrollment,
        facts: session_read_facts,
        ticket_authority,
        session_log: Arc::clone(&inventories.session_log),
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
    let _installed = interactive_sessions.set(
        switchboard_session_registration::InteractiveSessionCredentials::new(
            system.central_calls(),
            key_custody.clone(),
            Arc::clone(&credentials_store),
            provider_store_for_warm.clone(),
            clock.clone(),
        ),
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
        &inventories.mcp_tokens,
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
                approvals.acp_attachment,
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
                &inventories.repaired_turns,
            );
            let ports = Arc::new(
                crate::helper_turn_notifier_wiring::HostHelperTurnNoticePorts::new(
                    Arc::downgrade(store),
                    service_id.clone(),
                    front.clone(),
                    notice_credentials.clone(),
                    Arc::clone(&inventories.session_log),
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
    let keep_warm = KeepWarmCoordinator::new(calls, proof_provider, clock.clone())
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
    if let Some(store) = provider_store_for_warm {
        let runtime_client =
            KeepWarmRuntimePolicyClient::new(system.central_calls(), clock.clone());
        let resolver = Arc::new(
            crate::provider_cache_warm::CentralKeepWarmPolicyResolver::new(
                runtime_client,
                Arc::downgrade(&store),
            ),
        );
        for warm in &inventories.provider_cache_warms {
            warm.install_policy_resolver(resolver.clone());
        }
    }
    Ok(HostMessageServices {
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

/// Startup reload of admitted sessions' tokens runs before the MCP endpoints serve. A
/// missing or refused token file leaves its session usable over MCP; the operator re-admits
/// to repair its command line.
/// A store that cannot be read leaves every interactive proof refused (fail closed) until an
/// admission reloads successfully; the Host keeps serving managed sessions meanwhile.
pub(super) fn log_bearer_reload(
    reloaded: Result<
        switchboard_session_registration::BearerReloadReport,
        switchboard_session_registration::InteractiveAdmissionFailure,
    >,
) {
    match reloaded {
        Ok(report) => {
            if report.rebound > 0 || report.missing > 0 {
                tracing::info!(
                    rebound = report.rebound,
                    missing = report.missing,
                    outside_active_enrollment = report.outside_active_enrollment,
                    "re-bound admitted interactive session tokens"
                );
            }
            for (_, refusal) in report.refused {
                tracing::warn!(%refusal, next_step = refusal.next_step(), "an admitted session's token file was refused; its MCP tools work, its command line stays refused");
            }
        }
        Err(error) => {
            tracing::error!(
                %error,
                "admitted interactive sessions could not be read from credentials.sqlite; every admitted session's proof stays refused until the next successful reload"
            );
        }
    }
}

#[derive(Clone)]
pub(crate) struct HostMessageStartup {
    router_root: std::path::PathBuf,
    secrets_root: std::path::PathBuf,
    session_read_facts: Option<SessionReadHostFacts>,
    #[cfg(any(test, all(debug_assertions, feature = "runtime-test-support")))]
    session_custody_fixture: Option<KeychainDataKeyCustody>,
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    fixture: Option<HostMessageSystemFixture>,
}

impl HostMessageStartup {
    pub(crate) fn new(router_root: std::path::PathBuf, secrets_root: std::path::PathBuf) -> Self {
        Self {
            router_root,
            secrets_root,
            session_read_facts: None,
            #[cfg(any(test, all(debug_assertions, feature = "runtime-test-support")))]
            session_custody_fixture: None,
            #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
            fixture: None,
        }
    }
    /// The Host-start facts the session read tools are served with.
    pub(crate) fn with_session_read_facts(mut self, facts: SessionReadHostFacts) -> Self {
        self.session_read_facts = Some(facts);
        self
    }

    pub(super) fn router_root(&self) -> &std::path::Path {
        &self.router_root
    }

    pub(super) fn session_key_custody(&self) -> KeychainDataKeyCustody {
        #[cfg(any(test, all(debug_assertions, feature = "runtime-test-support")))]
        if let Some(custody) = &self.session_custody_fixture {
            return custody.clone();
        }
        KeychainDataKeyCustody::production(self.secrets_root.clone())
    }

    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(crate) fn with_session_key_custody_fixture(
        mut self,
        custody: KeychainDataKeyCustody,
    ) -> Self {
        self.session_custody_fixture = Some(custody);
        self
    }
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(crate) fn with_fixture(mut self, fixture: Option<HostMessageSystemFixture>) -> Self {
        self.fixture = fixture;
        self
    }

    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(super) async fn start(
        self,
        clock: Arc<dyn RuntimeClock>,
        directory: Arc<dyn RecipientSessionDirectory>,
        events: MessageSystemEvents,
    ) -> MessageSystem {
        let roots = MessageRoots::new(self.router_root, self.secrets_root);
        if let Some(fixture) = self.fixture {
            return (fixture.0)(roots, clock, directory, events).await;
        }
        MessageSystem::start(roots, clock, directory, events)
    }

    #[cfg(not(all(debug_assertions, feature = "runtime-test-support")))]
    pub(super) fn start(
        self,
        clock: Arc<dyn RuntimeClock>,
        directory: Arc<dyn RecipientSessionDirectory>,
        events: MessageSystemEvents,
    ) -> std::future::Ready<MessageSystem> {
        let roots = MessageRoots::new(self.router_root, self.secrets_root);
        std::future::ready(MessageSystem::start(roots, clock, directory, events))
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
type StartFixture = dyn Fn(
        MessageRoots,
        Arc<dyn RuntimeClock>,
        Arc<dyn RecipientSessionDirectory>,
        MessageSystemEvents,
    ) -> Pin<Box<dyn Future<Output = MessageSystem> + Send>>
    + Send
    + Sync;

/// Supplies an isolated, enrolled message system to the Host lifecycle test.
#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
#[derive(Clone)]
pub struct HostMessageSystemFixture(Arc<StartFixture>);

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl HostMessageSystemFixture {
    pub fn new(
        start: impl Fn(
            MessageRoots,
            Arc<dyn RuntimeClock>,
            Arc<dyn RecipientSessionDirectory>,
            MessageSystemEvents,
        ) -> Pin<Box<dyn Future<Output = MessageSystem> + Send>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self(Arc::new(start))
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl std::fmt::Debug for HostMessageSystemFixture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostMessageSystemFixture")
            .finish_non_exhaustive()
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl PartialEq for HostMessageSystemFixture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
impl Eq for HostMessageSystemFixture {}

struct LocalMessageDirectory {
    directory: Arc<dyn RecipientSessionDirectory>,
    clock: Arc<dyn RuntimeClock>,
}

impl MessageSessionDirectory for LocalMessageDirectory {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(async move {
            let deadline = self.clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET);
            match self
                .directory
                .query_until(session_id, self.clock.as_ref(), deadline)
                .await
            {
                RecipientSessionAnswer::KnownOnce => MessageSessionPresence::KnownOnce,
                RecipientSessionAnswer::SessionClosed => MessageSessionPresence::SessionClosed,
                RecipientSessionAnswer::UnknownSession => MessageSessionPresence::UnknownSession,
                RecipientSessionAnswer::AmbiguousSession => {
                    MessageSessionPresence::AmbiguousSession
                }
                RecipientSessionAnswer::CouldNotTell => MessageSessionPresence::CouldNotTell,
            }
        })
    }
}

struct HostMessageAdmission {
    front: MessageFront,
    directory: Arc<LocalMessageDirectory>,
}

impl MessageCallerAdmission for HostMessageAdmission {
    fn admit_inbox_reader(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedInboxReader> {
        Box::pin(async move {
            let machine_id = self.front.available_machine()?;
            V0MessageAdmission::new(machine_id, self.directory.clone())
                .admit_inbox_reader(reported)
                .await
        })
    }

    fn admit(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedLocalSession> {
        Box::pin(async move {
            let machine_id = self.front.available_machine()?;
            V0MessageAdmission::new(machine_id, self.directory.clone())
                .admit(reported)
                .await
        })
    }
}

pub(super) fn v0_message_admission(
    front: MessageFront,
    directory: Arc<dyn RecipientSessionDirectory>,
    clock: Arc<dyn RuntimeClock>,
) -> Arc<dyn MessageCallerAdmission> {
    Arc::new(HostMessageAdmission {
        front,
        directory: Arc::new(LocalMessageDirectory { directory, clock }),
    })
}

#[cfg(test)]
pub(crate) fn v0_message_admission_for_test(
    machine_id: switchboard_coordination_ports::message_tools::MachineId,
    directory: Arc<dyn RecipientSessionDirectory>,
    clock: Arc<dyn RuntimeClock>,
) -> V0MessageAdmission {
    V0MessageAdmission::new(
        machine_id,
        Arc::new(LocalMessageDirectory { directory, clock }),
    )
}

pub(super) struct HostCustodyEvents;

impl CustodyEventSink for HostCustodyEvents {
    fn record_event(&self, event: CustodyTaskEvent) {
        match event {
            CustodyTaskEvent::Flush(report) if !report.issues.is_empty() => {
                tracing::warn!(
                    count = report.issues.len(),
                    "Mac message custody flush issues"
                );
            }
            CustodyTaskEvent::Failed(_) => tracing::warn!("Mac message custody task failed"),
            CustodyTaskEvent::Operator(_) => tracing::warn!("Mac message custody needs attention"),
            CustodyTaskEvent::Flush(_) | CustodyTaskEvent::Receipt(_) => {}
        }
    }
}
