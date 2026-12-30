#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Host assembly and adapters wiring `collaboration_runtime::provider_cache_warm` into
//! provider supervisors and the Central keep-warm policy link.
//!
//! Pure state machines live in `provider_session_machines`, and timer/lookup/submission
//! execution lives in `collaboration_runtime::provider_cache_warm`. This module only
//! constructs runtimes, translates snapshots/change notices, and injects Host ports.

mod central_policy_resolver;
mod supervisor_submitter;
mod terminal_claude_warm;
pub(crate) use terminal_claude_warm::terminal_coordinator;

pub(crate) use central_policy_resolver::CentralKeepWarmPolicyResolver;
#[cfg(test)]
pub(crate) use collaboration_runtime::provider_cache_warm::WARM_PROMPT_TEXT;
pub(crate) use collaboration_runtime::provider_cache_warm::{
    SessionModelLedger, WarmPolicyResolver, WarmPromptSubmitter, WarmRun,
};
pub(crate) use supervisor_submitter::SupervisorWarmPromptSubmitter;
pub use supervisor_submitter::WarmAccountPinGate;

use crate::provider_settings_section::CacheWarmSetting;
use collaboration_protocol::{EndpointRef, ProviderKind};
use collaboration_runtime::provider_cache_warm::{
    ANTIGRAVITY_DEFAULT_POLICY_CADENCE, CLAUDE_DEFAULT_POLICY_CADENCE, ProviderCacheWarmRuntime,
    WarmChangeNotice, WarmChangeScope, WarmHarness,
};
use provider_session_machines::{
    cache_warm_machine::WarmCadence, cache_warm_policy::PolicyWarmCadence,
    session_owner::ObservedOwnTurn, session_setting_machine::SettingValueId,
};
use router_clock::RuntimeClock;
use session_event_model::{SessionEvent, SessionState, StopReason, TurnOutcome};
use std::{sync::Arc, time::Duration};
use switchboard_coordination_ports::keep_warm_tools::{
    HarnessKind, KeepWarmModelWire, KeepWarmScopeWire,
};
use switchboard_message_system::keep_warm_tool_port::KeepWarmChangeNotice;

/// Host adapter wrapping `ProviderCacheWarmRuntime` for one provider endpoint.
pub(crate) struct ProviderCacheWarm {
    runtime: Arc<ProviderCacheWarmRuntime>,
}

/// The wire name of a model the owner confirmed; a model the wire cannot
/// name (blank, too long, inner whitespace) is sent as unknown.
pub(crate) fn wire_model(confirmed: &SettingValueId) -> Option<KeepWarmModelWire> {
    KeepWarmModelWire::normalize(&confirmed.0).ok()
}

fn harness_for_provider(provider: ProviderKind) -> Option<WarmHarness> {
    match provider {
        ProviderKind::Codex => None,
        ProviderKind::ClaudeCode => Some(WarmHarness::Claude),
        ProviderKind::Cursor => Some(WarmHarness::Cursor),
        ProviderKind::Antigravity => Some(WarmHarness::Antigravity),
    }
}

fn warm_harness_from_wire(harness: &HarnessKind) -> Option<WarmHarness> {
    match harness {
        HarnessKind::Claude => Some(WarmHarness::Claude),
        HarnessKind::Codex => Some(WarmHarness::Codex),
        HarnessKind::Cursor => Some(WarmHarness::Cursor),
        HarnessKind::Antigravity => Some(WarmHarness::Antigravity),
    }
}

fn warm_notice_from_wire(notice: &KeepWarmChangeNotice) -> Option<WarmChangeNotice> {
    let harness = warm_harness_from_wire(&notice.harness)?;
    let scope = match &notice.scope {
        KeepWarmScopeWire::Org { id } => WarmChangeScope::Org(id.as_str().to_owned()),
        KeepWarmScopeWire::Workspace { id } => WarmChangeScope::Workspace(id.as_str().to_owned()),
        KeepWarmScopeWire::Machine { id } => WarmChangeScope::Machine(id.as_str().to_owned()),
        KeepWarmScopeWire::Session { id } => WarmChangeScope::Session(id.as_str().to_owned()),
    };
    Some(WarmChangeNotice { scope, harness })
}

fn standalone_cadence_from_setting(setting: CacheWarmSetting) -> Option<WarmCadence> {
    setting.enabled.then(|| WarmCadence {
        every: Duration::from_secs(u64::from(setting.every_minutes) * 60),
        keep_warm_for: Duration::from_secs(u64::from(setting.for_hours) * 3600),
    })
}

fn policy_cadence_from_setting(setting: CacheWarmSetting) -> Option<PolicyWarmCadence> {
    setting.enabled.then(|| PolicyWarmCadence {
        every: Duration::from_secs(u64::from(setting.every_minutes) * 60),
        keep_warm_for: Duration::from_secs(u64::from(setting.for_hours) * 3600),
    })
}

/// The cadence a managed session warms at until Central first answers: its
/// local setting, else Central's compiled default for the harness.
fn managed_fallback(
    harness: WarmHarness,
    setting: Option<CacheWarmSetting>,
) -> Option<PolicyWarmCadence> {
    match (setting, harness) {
        (Some(setting), _) => policy_cadence_from_setting(setting),
        (None, WarmHarness::Claude) => Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        (None, WarmHarness::Antigravity) => Some(ANTIGRAVITY_DEFAULT_POLICY_CADENCE),
        (None, WarmHarness::Cursor | WarmHarness::Codex) => None,
    }
}

impl ProviderCacheWarm {
    /// Standalone adapter for a Claude, Cursor or Antigravity endpoint whose
    /// local setting is on.
    pub(crate) fn for_provider(
        provider: ProviderKind,
        setting: Option<CacheWarmSetting>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
        models: Arc<SessionModelLedger>,
    ) -> Option<Arc<Self>> {
        let cadence = setting.and_then(standalone_cadence_from_setting)?;
        let harness = harness_for_provider(provider)?;
        Some(Arc::new(Self {
            runtime: ProviderCacheWarmRuntime::for_standalone(
                harness, cadence, endpoint, clock, submitter, models,
            ),
        }))
    }

    /// Central-managed adapter for any provider with a keep-warm harness. With no
    /// local setting, the offline fallback is Central's compiled default: Claude
    /// 55m / 3h, Antigravity 25m / 3h, Cursor off.
    pub(crate) fn for_managed_provider(
        provider: ProviderKind,
        fallback_setting: Option<CacheWarmSetting>,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
        models: Arc<SessionModelLedger>,
    ) -> Option<Arc<Self>> {
        let harness = harness_for_provider(provider)?;
        let standalone_cadence = fallback_setting.and_then(standalone_cadence_from_setting);
        let managed_fallback = managed_fallback(harness, fallback_setting);
        Some(Arc::new(Self {
            runtime: ProviderCacheWarmRuntime::for_managed(
                harness,
                standalone_cadence,
                managed_fallback,
                endpoint,
                clock,
                submitter,
                models,
            ),
        }))
    }

    /// The session-model ledger shared by every endpoint's runtime, for a
    /// session's self-toggle to name its confirmed model.
    pub(crate) fn model_ledger(&self) -> Arc<SessionModelLedger> {
        self.runtime.session_models()
    }

    /// Installs the Central policy resolver once `MessageSystem` starts.
    pub(crate) fn install_policy_resolver(&self, resolver: Arc<dyn WarmPolicyResolver>) {
        self.runtime.install_policy_resolver(resolver);
    }

    /// Translates a Central keep-warm mutation notice for the runtime worker.
    pub(crate) fn notify_policy_changed(&self, notice: &KeepWarmChangeNotice) {
        if let Some(notice) = warm_notice_from_wire(notice) {
            self.runtime.notify_policy_changed(&notice);
        }
    }

    /// Forwarded for focused Host tests exercising the live-event boundary directly.
    #[cfg(test)]
    pub(crate) fn observe_live_event(&self, session_id: &str, run: WarmRun, event: &SessionEvent) {
        self.runtime.observe_live_event(session_id, run, event);
    }

    /// Stops every timer, lookup, and submit fence on Host shutdown.
    pub(crate) async fn shutdown(&self) {
        self.runtime.shutdown().await;
    }
}

/// Composes cache-warm adapters for Claude Code, Cursor, and Antigravity endpoints.
pub(crate) fn compose_provider_cache_warms(
    endpoints: Vec<(ProviderKind, EndpointRef, Option<CacheWarmSetting>)>,
    gate: Option<supervisor_submitter::WarmGateSlot>,
    helper_turn_notifier: Option<collaboration_runtime::helper_turn_notifier::HelperTurnNotifier>,
    has_central: bool,
    supervisor: Option<&Arc<crate::ExternalProviderSupervisor>>,
    store: Option<&Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>>,
    clock: Arc<dyn RuntimeClock>,
) -> Vec<Arc<ProviderCacheWarm>> {
    let (Some(supervisor), Some(store)) = (supervisor, store) else {
        return Vec::new();
    };
    let mut warms = Vec::new();
    let models = Arc::new(SessionModelLedger::default());
    for (provider, endpoint, setting) in endpoints {
        let submitter = Arc::new(
            SupervisorWarmPromptSubmitter::new(Arc::clone(supervisor), Arc::clone(store))
                .with_account_pin_gate(gate.clone())
                .with_helper_turn_notifier(helper_turn_notifier.clone()),
        );
        let warm = if has_central {
            ProviderCacheWarm::for_managed_provider(
                provider,
                setting,
                endpoint.clone(),
                clock.clone(),
                submitter,
                Arc::clone(&models),
            )
        } else {
            ProviderCacheWarm::for_provider(
                provider,
                setting,
                endpoint.clone(),
                clock.clone(),
                submitter,
                Arc::clone(&models),
            )
        };
        if let Some(warm) = warm
            && supervisor.install_owner_snapshot_observer(&endpoint, warm.clone())
        {
            warms.push(warm);
        }
    }
    warms
}

impl crate::session_owner_door::SessionOwnerSnapshotObserver for ProviderCacheWarm {
    fn observe(
        &self,
        session: &str,
        owner_seq: u64,
        previous: &provider_session_machines::session_owner::SessionSnapshot,
        current: &provider_session_machines::session_owner::SessionSnapshot,
    ) {
        use provider_session_machines::session_lifecycle_machine::SessionLifecycle;

        // A watch may coalesce an unload and reload into a direct generation change.
        if previous.lifecycle != current.lifecycle
            && let SessionLifecycle::Live { generation } = previous.lifecycle
        {
            let run = WarmRun {
                owner_seq,
                owner: previous.owner,
                generation,
            };
            self.runtime.observe_live_event(
                session,
                run,
                &SessionEvent::StateChanged {
                    state: SessionState::Unloaded,
                },
            );
            self.runtime.forget_session_model_for_run(session, run);
        }
        let SessionLifecycle::Live { generation } = current.lifecycle else {
            return;
        };
        let run = WarmRun {
            owner_seq,
            owner: current.owner,
            generation,
        };
        // Before any turn event, so the lookup a turn end starts names the model.
        if previous.settings != current.settings || previous.lifecycle != current.lifecycle {
            self.runtime
                .observe_session_settings(session, run, &current.settings);
        }
        // The program worked by itself. That is a real turn, so the clock counts from its end;
        // a watch that skipped its start still shows it here, ended.
        if previous.own_turn != current.own_turn
            && let Some(own) = current.own_turn
        {
            let turn_id = own.turn().0.to_string();
            if previous.own_turn.map(ObservedOwnTurn::turn) != Some(own.turn())
                && let Ok(input_id) = session_event_model::InputId::new(turn_id.clone())
            {
                let started = SessionEvent::TurnStarted {
                    turn_id: turn_id.clone(),
                    input_id,
                };
                self.runtime.observe_live_event(session, run, &started);
            }
            if own.running_turn().is_none() {
                let ended = SessionEvent::TurnEnded {
                    turn_id,
                    outcome: TurnOutcome::Ended {
                        stop_reason: StopReason::EndTurn,
                        local_cause: None,
                    },
                };
                self.runtime.observe_live_event(session, run, &ended);
            }
        }
        if previous.last_live_turn != current.last_live_turn
            && let Some(last) = &current.last_live_turn
        {
            if previous
                .foreground
                .as_ref()
                .is_none_or(|foreground| foreground.turn != last.turn)
            {
                self.runtime.observe_live_event(
                    session,
                    run,
                    &SessionEvent::TurnStarted {
                        turn_id: last.turn.0.to_string(),
                        input_id: last.input.clone(),
                    },
                );
            }
            self.runtime.observe_live_event(
                session,
                run,
                &SessionEvent::TurnEnded {
                    turn_id: last.turn.0.to_string(),
                    outcome: last.outcome.clone(),
                },
            );
        }
        if previous.foreground != current.foreground
            && let Some(active) = &current.foreground
        {
            self.runtime.observe_live_event(
                session,
                run,
                &SessionEvent::TurnStarted {
                    turn_id: active.turn.0.to_string(),
                    input_id: active.input.clone(),
                },
            );
        }
        if previous.recent_steer != current.recent_steer
            && let Some(steer) = &current.recent_steer
        {
            self.runtime.observe_live_event(
                session,
                run,
                &SessionEvent::InputAccepted {
                    turn_id: steer.turn.0.to_string(),
                    input_id: steer.input.clone(),
                },
            );
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn warm_models_for_test(&self) -> Option<&dyn crate::session_owner_door::WarmModelLookup> {
        Some(self)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl crate::session_owner_door::WarmModelLookup for ProviderCacheWarm {
    fn confirmed_model(&self, session: &str) -> Option<SettingValueId> {
        self.model_ledger().model_for_local_session(session)
    }
}

#[cfg(test)]
#[path = "provider_cache_warm_test.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
mod fixture_composition {
    use super::{
        EndpointRef, KeepWarmChangeNotice, ProviderCacheWarm, ProviderKind, RuntimeClock,
        SessionModelLedger, SupervisorWarmPromptSubmitter, WarmPolicyResolver, WarmPromptSubmitter,
    };
    use crate::{
        ExternalProviderSupervisor,
        external_provider_supervisor::supervisor_named_points::{
            CacheWarmHistory, ConnectMockAcp, WarmFixturePorts,
        },
    };
    use std::{
        path::PathBuf,
        pin::Pin,
        sync::{Arc, OnceLock},
    };

    impl ExternalProviderSupervisor {
        pub async fn cache_warm_history_for_test(
            root: PathBuf,
            count: usize,
            last_boot_retired: bool,
            pinned_count: usize,
            connect: ConnectMockAcp,
        ) -> CacheWarmHistory {
            CacheWarmHistory::new(
                Arc::new(OnceLock::<Arc<ProviderCacheWarm>>::new()),
                root,
                count,
                last_boot_retired,
                pinned_count,
                connect,
            )
            .await
        }
    }
    impl WarmFixturePorts for OnceLock<Arc<ProviderCacheWarm>> {
        fn submitter(
            &self,
            supervisor: Arc<ExternalProviderSupervisor>,
            store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
        ) -> Arc<dyn WarmPromptSubmitter> {
            Arc::new(SupervisorWarmPromptSubmitter::new(supervisor, store))
        }
        #[expect(
            clippy::expect_used,
            reason = "The test requires a managed Antigravity endpoint"
        )]
        fn install(
            &self,
            supervisor: &ExternalProviderSupervisor,
            endpoint: EndpointRef,
            clock: Arc<dyn RuntimeClock>,
            submitter: Arc<dyn WarmPromptSubmitter>,
            models: Arc<SessionModelLedger>,
            resolver: Arc<dyn WarmPolicyResolver>,
        ) {
            let warm = ProviderCacheWarm::for_managed_provider(
                ProviderKind::Antigravity,
                None,
                endpoint.clone(),
                clock,
                submitter,
                models,
            )
            .expect("managed harness");
            warm.install_policy_resolver(resolver);
            assert!(supervisor.install_owner_snapshot_observer(&endpoint, warm.clone()));
            assert!(self.set(warm).is_ok());
        }
        fn notify_policy_changed(&self, notice: &KeepWarmChangeNotice) {
            if let Some(warm) = self.get() {
                warm.notify_policy_changed(notice);
            }
        }
        fn shutdown(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(async move {
                if let Some(warm) = self.get() {
                    warm.shutdown().await;
                }
            })
        }
    }
}
