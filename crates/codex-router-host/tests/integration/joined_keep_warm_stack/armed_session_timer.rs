//! A real cache-warm runtime armed for the caller's session: it resolves the
//! session's policy from real Tokio Central over the Mac's live link, sleeps on
//! the journey's one manual clock, and is fed the keep-warm coordinator's
//! change notices, so a toggle is observed fencing an armed warm timer.
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use collaboration_protocol::{EndpointId, EndpointRef, SessionRef};
use collaboration_runtime::provider_cache_warm::{
    ProviderCacheWarmRuntime, ResolvedSessionWarmPolicy, WarmChangeNotice, WarmChangeScope,
    WarmHarness, WarmModelFence, WarmPolicyLookup, WarmPolicyResolveFuture, WarmPolicyResolver,
    WarmPromptFuture, WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun, WarmSessionScope,
};
use provider_session_machines::{
    SessionGeneration,
    cache_warm_policy::PolicyWarmCadence,
    session_owner::{ConnectionEpoch, OwnerAddress, OwnerIncarnation},
    session_setting_machine::SettingValueId,
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock as _};
use session_event_model::{InputId, SessionEvent, StopReason, TurnOutcome};
use switchboard_coordination_ports::keep_warm_tools::{
    CentralSessionId, HarnessKind, KeepWarmPolicyWire, KeepWarmScopeWire,
};
use switchboard_message_system::keep_warm_tool_port::{
    KeepWarmChangeNotice, KeepWarmRuntimePolicyClient,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const LOOKUP_BUDGET: Duration = Duration::from_secs(10);

/// How often an idle managed session re-asks Central for its policy.
pub(super) const POLICY_POLL: Duration = Duration::from_secs(5 * 60);

/// Waits until a sleep constructed after `checkpoint` for `deadline` has been
/// polled and is still armed: the runtime has settled its last answer and
/// armed its next policy poll. Returns that wait's registration id.
pub(super) async fn armed_timer_at(
    clock: &ManualClock,
    checkpoint: usize,
    deadline: ClockInstant,
) -> usize {
    loop {
        if let Some(wait) = clock
            .wait_registrations_since(checkpoint)
            .into_iter()
            .find(|wait| {
                wait.deadline == deadline && wait.first_polled_at.is_some() && !wait.dropped
            })
        {
            return wait.id;
        }
        tokio::task::yield_now().await;
    }
}

/// The deadline of the next policy poll armed now.
pub(super) fn next_poll(clock: &ManualClock) -> ClockInstant {
    deadline_after(clock, POLICY_POLL)
}

/// The deadline `wait` from now on the journey's clock.
pub(super) fn deadline_after(clock: &ManualClock, wait: Duration) -> ClockInstant {
    clock.monotonic_now().after(wait)
}

/// Where the coordinator's change hook finds the runtime once the journey arms it.
pub(super) type WarmRuntimeSlot = Arc<OnceLock<Arc<ProviderCacheWarmRuntime>>>;

/// Hands a committed keep-warm change to the armed runtime, as the Host's
/// adapter does, once there is one.
pub(super) fn forward_change(slot: &WarmRuntimeSlot, notice: &KeepWarmChangeNotice) {
    if let Some(runtime) = slot.get() {
        runtime.notify_policy_changed(&WarmChangeNotice {
            scope: match &notice.scope {
                KeepWarmScopeWire::Org { id } => WarmChangeScope::Org(id.as_str().to_owned()),
                KeepWarmScopeWire::Workspace { id } => {
                    WarmChangeScope::Workspace(id.as_str().to_owned())
                }
                KeepWarmScopeWire::Machine { id } => {
                    WarmChangeScope::Machine(id.as_str().to_owned())
                }
                KeepWarmScopeWire::Session { id } => {
                    WarmChangeScope::Session(id.as_str().to_owned())
                }
            },
            harness: warm_harness(&notice.harness),
        });
    }
}

fn warm_harness(harness: &HarnessKind) -> WarmHarness {
    match harness {
        HarnessKind::Claude => WarmHarness::Claude,
        HarnessKind::Codex => WarmHarness::Codex,
        HarnessKind::Cursor => WarmHarness::Cursor,
        HarnessKind::Antigravity => WarmHarness::Antigravity,
    }
}

/// Asks Central for the caller's effective policy on the live link and
/// reports each answer to the journey.
struct LiveLinkResolver {
    client: KeepWarmRuntimePolicyClient,
    session: CentralSessionId,
    answers: mpsc::UnboundedSender<Result<KeepWarmPolicyWire, String>>,
}

impl WarmPolicyResolver for LiveLinkResolver {
    fn resolve_policy<'a>(
        &'a self,
        _target: SessionRef,
        _harness: WarmHarness,
        _confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a> {
        Box::pin(async move {
            let effective = match self.client.registered_link() {
                Some(link) => self
                    .client
                    .resolve_for_session_on(&link, self.session.clone(), None, LOOKUP_BUDGET)
                    .await
                    .map_err(|refusal| format!("{refusal:?}")),
                None => Err("no registered Central link".to_owned()),
            };
            let _ = self.answers.send(
                effective
                    .as_ref()
                    .map(|effective| effective.policy)
                    .map_err(Clone::clone),
            );
            let Ok(effective) = effective else {
                return WarmPolicyLookup::Unavailable { scope: None };
            };
            WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy {
                cadence: match effective.policy {
                    KeepWarmPolicyWire::Disabled {} => None,
                    KeepWarmPolicyWire::Enabled {
                        every_minutes,
                        for_hours,
                    } => Some(PolicyWarmCadence {
                        every: Duration::from_secs(u64::from(every_minutes) * 60),
                        keep_warm_for: Duration::from_secs(u64::from(for_hours) * 3600),
                    }),
                },
                scope: Some(WarmSessionScope {
                    organization_id: effective.subject.organization_id.as_str().to_owned(),
                    workspace_id: effective.subject.workspace_id.as_str().to_owned(),
                    machine_id: effective.subject.machine_id.as_str().to_owned(),
                    central_session_id: effective.subject.session_id.as_str().to_owned(),
                }),
            })
        })
    }
}

/// Records every warm prompt the runtime sends.
struct RecordingSubmitter {
    sent: mpsc::UnboundedSender<InputId>,
}

impl WarmPromptSubmitter for RecordingSubmitter {
    fn submit_warm_prompt(
        &self,
        _target: SessionRef,
        _run: WarmRun,
        input_id: InputId,
        fence: CancellationToken,
        _model: WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        Box::pin(async move {
            if fence.is_cancelled() {
                return Err(WarmPromptRefusalReason::SessionBusy);
            }
            let _ = self.sent.send(input_id);
            Ok(())
        })
    }
}

pub(super) struct ArmedSessionTimer {
    pub(super) runtime: Arc<ProviderCacheWarmRuntime>,
    answers: mpsc::UnboundedReceiver<Result<KeepWarmPolicyWire, String>>,
    pub(super) prompts: mpsc::UnboundedReceiver<InputId>,
    local_session: String,
}

impl ArmedSessionTimer {
    pub(super) fn start(
        client: KeepWarmRuntimePolicyClient,
        clock: Arc<ManualClock>,
        session: CentralSessionId,
        harness: &HarnessKind,
        local_session: &str,
    ) -> Result<Self, String> {
        let (answer_sender, answers) = mpsc::unbounded_channel();
        let (prompt_sender, prompts) = mpsc::unbounded_channel();
        let service_id = "019f0000-0000-7000-8000-000000005994"
            .to_owned()
            .try_into()
            .map_err(|_| "the fixture service id is not a UUIDv7".to_owned())?;
        let endpoint_id = EndpointId::try_from("claude-local".to_owned())
            .map_err(|_| "the fixture endpoint id is invalid".to_owned())?;
        let runtime = ProviderCacheWarmRuntime::for_managed(
            warm_harness(harness),
            None,
            None,
            EndpointRef {
                service_id,
                endpoint_id,
            },
            clock,
            Arc::new(RecordingSubmitter {
                sent: prompt_sender,
            }),
            Arc::default(),
        );
        runtime.install_policy_resolver(Arc::new(LiveLinkResolver {
            client,
            session,
            answers: answer_sender,
        }));
        Ok(Self {
            runtime,
            answers,
            prompts,
            local_session: local_session.to_owned(),
        })
    }

    /// A real turn starts and ends, arming the session's warm timer from Central's answer.
    pub(super) fn end_real_turn(&self) -> Result<(), String> {
        let input_id =
            InputId::new("real-input").map_err(|_| "the fixture input id is invalid".to_owned())?;
        self.run_turn("real-turn", input_id);
        Ok(())
    }

    /// The turn a sent warm prompt started runs and ends, as its owner would
    /// report it: a warm turn, so the runtime re-resolves and re-arms the next
    /// warm prompt without extending the real-work window.
    pub(super) fn end_warm_turn(&self, warm_input: InputId) {
        self.run_turn("warm-turn", warm_input);
    }

    fn run_turn(&self, turn_id: &str, input_id: InputId) {
        let run = fixture_run();
        self.runtime.observe_live_event(
            &self.local_session,
            run,
            &SessionEvent::TurnStarted {
                turn_id: turn_id.to_owned(),
                input_id,
            },
        );
        self.runtime.observe_live_event(
            &self.local_session,
            run,
            &SessionEvent::TurnEnded {
                turn_id: turn_id.to_owned(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            },
        );
    }

    /// Whether the runtime has asked Central nothing since its last answer was read.
    pub(super) fn asked_nothing_more(&mut self) -> bool {
        self.answers.try_recv().is_err()
    }

    /// Central's answer to the runtime's next lookup, or why it gave none
    /// (including the runtime stopping before it looked up again).
    pub(super) async fn next_answer(&mut self) -> Result<KeepWarmPolicyWire, String> {
        self.answers
            .recv()
            .await
            .unwrap_or_else(|| Err("the runtime stopped before its next lookup".to_owned()))
    }
}

fn fixture_run() -> WarmRun {
    let id = uuid::Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_5995);
    WarmRun {
        owner_seq: 1,
        owner: OwnerAddress {
            incarnation: OwnerIncarnation(id),
            connection_epoch: ConnectionEpoch(id),
        },
        generation: SessionGeneration::UNTRACKED,
    }
}
