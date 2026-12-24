//! A second harness used to drive the production session owner in tests.

#[path = "session_owner_scripted_harness_loss_test_support.rs"]
mod loss;
#[path = "session_owner_scripted_harness_work_test_support.rs"]
mod work;
pub(super) use loss::{PolicySignal, refuse_session_request};
pub(super) use work::{assert_pending, assert_prompt_end, exact_prompt_offer, exact_prompt_take};

use crate::{
    external_provider_approval_context::ExternalProviderApprovalContext,
    host_request_policy::HostRequestPayloads,
    session_owner_lifecycle_reports::{OwnerHarnessPayloads, SessionHarnessBinding},
};
use collaboration_contracts::{HubEvent, SessionEventAttachment};
use provider_session_machines::{
    SessionGeneration,
    harness_lifecycle::{
        AcceptedRunSettings, ActivationRefusal, ActivationSetup, ApprovalLease,
        ApprovalLeaseBinding, ApprovalLeaseRefusalReason, BeforeOfferApprovalLeaseRefusal,
        CatalogueFact, CatalogueRequest, CloseFact, CreateAttempt, CreatedSetupFact,
        CreatedSetupReport, EventRefusal, ExactTurn, HarnessOwnerEvents, HarnessOwnerRecovery,
        HarnessProvider, HarnessSessionId, Held, LifecycleRefusal, LifecycleReply,
        ObservedRunActivity, ObservedTurnApprovalLeaseRefusal, OpenAttempt, OpenRequest,
        OpeningFact, OpeningFailure, OwnerHarnessBinding, PermissionModeReport, ReplayCompleteness,
        RestoreLoadReadback, RestoreSettingRefusal, RestoredOpening, RunRetirement,
        SessionCreatedSetupFact, SessionLifecycleFact, SessionLifecyclePort, SessionObservation,
        SettingAttempt, SettingFact, SetupReport, SlotEvidence, StreamTurn,
    },
    session_lifecycle_machine::{CloseAttempt, LoadAttempt, RestoreVia},
    session_owner::{
        DispatchAuthorization, OwnerAddress, OwnerEvidence, OwnerIncarnation, OwnerInputEvidence,
        ReplyAdmission, ReservedWorkReply, RestoredMode, RunAttempt, TurnMembership,
    },
};
use session_event_model::{
    CapabilityReport, InputId, ProviderAuthStatus, SessionEvent, SessionItem, SessionItemKind,
    SessionSettings, SkillView,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::task::TaskTracker;
use uuid::Uuid;

pub(super) const SCRIPTED_SESSION: &str = "scripted-session";
pub(super) const REPLAY_TEXTS: [&str; 2] = ["first saved item", "second saved item"];
pub(super) const LIVE_TEXT: &str = "first live item";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ScriptObservation {
    Bound(OwnerAddress),
    CreateOpened(CreateAttempt),
    Configured(CreateAttempt),
    Replayed(RunAttempt<LoadAttempt>),
    ReplayLost(RunAttempt<LoadAttempt>),
    Activated(ActivationSetup),
    ActivationRefused(ActivationSetup, ActivationRefusal),
    SkillsReported,
    LiveReported,
    PromptOffered(DispatchAuthorization),
    PromptHeld(DispatchAuthorization),
    PromptTaken(DispatchAuthorization),
    PromptReceived(DispatchAuthorization),
    SettingTaken(DispatchAuthorization),
    CloseNotOffered(RunAttempt<CloseAttempt>),
    /// The owner's local stop reached the harness's `begin_cancel`.
    CancelBegun(DispatchAuthorization),
    /// The owner's local stop reached the harness's `send_cancel`.
    CancelSent(DispatchAuthorization),
    SteerTaken(
        DispatchAuthorization,
        provider_session_machines::session_turn_machine::TurnId,
    ),
    ObservedLeaseRefused {
        turn: ExactTurn,
        operation: collaboration_protocol::OperationId,
    },
    OwnerGivenUp {
        incarnation: OwnerIncarnation,
        asked: BTreeSet<InputId>,
        evidence: OwnerEvidence,
    },
    Closed(RunAttempt<CloseAttempt>),
    Retired(SessionGeneration),
}

pub(super) struct ScriptedHarness {
    tasks: TaskTracker,
    journal: mpsc::UnboundedSender<ScriptObservation>,
    replay: ReplayCapture,
    owners: Mutex<BTreeMap<OwnerIncarnation, Arc<Mutex<BindingState>>>>,
    controls: ScriptControls,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ScriptedWork {
    #[default]
    Complete,
    UnavailableRecovery,
    HoldPromptReply,
    ReceivedOnly,
    CoalescePromptAndSteer,
    RefuseObservedLease,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OfferedWorkKind {
    Prompt,
    Steer,
    Setting,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ScriptedSetting {
    #[default]
    Unavailable,
    UnknownReply,
}

#[derive(Clone, Default)]
pub(super) struct ScriptControls {
    pub(super) setting: ScriptedSetting,
    pub(super) close_not_offered: bool,
    pub(super) hold_cancel_drain: bool,
    pub(super) drop_bridge_on_give_up: bool,
    pub(super) work: ScriptedWork,
    pub(super) hold_next_prompt_take: Arc<AtomicBool>,
    pub(super) refuse_next_activation: Arc<AtomicBool>,
    pub(super) pause_replay: Arc<Mutex<Option<oneshot::Sender<PausedReplay>>>>,
    pub(super) policy: Option<
        Arc<dyn provider_session_machines::session_owner::RequestPolicy<HostRequestPayloads>>,
    >,
    /// When set, a load's history and the live stream are ACP `session/update` bodies run
    /// through the real ACP projection instead of the plain scripted items.
    pub(super) acp_turns: Option<Arc<AcpTurns>>,
}

/// ACP `session/update` bodies: what a load replays, and what each activation streams.
#[derive(Default)]
pub(super) struct AcpTurns {
    pub(super) replay: Vec<serde_json::Value>,
    pub(super) live: Vec<serde_json::Value>,
}

/// A fresh real projection for one opened session, as the ACP reader keeps one per run.
fn acp_projection() -> acp_client_runtime::acp_projection_fixture::AcpProjectionFixture {
    acp_client_runtime::acp_projection_fixture::AcpProjectionFixture::new(
        SCRIPTED_SESSION,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
    )
}

pub(super) struct PausedReplay {
    pub(super) run: RunAttempt<LoadAttempt>,
    pub(super) captured: Vec<SessionEvent>,
    readback: RestoreLoadReadback,
    events: SessionLifecyclePort,
    reply: LifecycleReply<OpeningFact>,
}

impl PausedReplay {
    /// Finish the old capture and deliberately send its original reply after retirement.
    pub(super) async fn complete_late(mut self) -> Result<(), EventRefusal> {
        self.captured.push(item_event(REPLAY_TEXTS[1]));
        let admission = self
            .events
            .send(SessionLifecycleFact::Replay {
                run: self.run,
                history: self
                    .captured
                    .into_iter()
                    .map(SessionObservation::Event)
                    .collect(),
            })
            .await;
        self.reply.send(OpeningFact::Restored {
            run: self.run,
            opening: RestoredOpening::Loaded {
                readback: self.readback,
                accepted_mode_fallback: None,
                replay: ReplayCompleteness::Complete,
            },
        });
        admission
    }
}

#[derive(Clone, Copy)]
pub(super) enum ReplayCapture {
    Complete,
    Interrupted,
}

impl ReplayCapture {
    fn capture(self) -> Result<Vec<SessionEvent>, OpeningFailure> {
        REPLAY_TEXTS
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                if index == 1 && matches!(self, Self::Interrupted) {
                    Err(OpeningFailure::ReplayNotKnown)
                } else {
                    Ok(item_event(text))
                }
            })
            .collect()
    }
}

impl ScriptedHarness {
    pub(super) fn new(
        tasks: TaskTracker,
        replay: ReplayCapture,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<ScriptObservation>) {
        Self::with_controls(tasks, replay, ScriptControls::default())
    }

    pub(super) fn with_controls(
        tasks: TaskTracker,
        replay: ReplayCapture,
        controls: ScriptControls,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<ScriptObservation>) {
        let (journal, observations) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                tasks,
                journal,
                replay,
                owners: Mutex::default(),
                controls,
            }),
            observations,
        )
    }

    pub(super) fn owner_events(
        &self,
        owner: OwnerIncarnation,
    ) -> Option<Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>> {
        let state = lock(&self.owners).get(&owner)?.clone();
        lock(&state).owner_events.clone()
    }

    pub(super) fn take_prompt_reply(
        &self,
        owner: OwnerIncarnation,
    ) -> Option<(DispatchAuthorization, ReservedWorkReply)> {
        let state = lock(&self.owners).get(&owner)?.clone();
        lock(&state).prompt_reply.take()
    }

    pub(super) fn finish_prompt(&self, owner: OwnerIncarnation) -> Option<DispatchAuthorization> {
        let (authorization, reply) = self.take_prompt_reply(owner)?;
        work::finish_prompt(authorization.clone(), reply);
        Some(authorization)
    }

    pub(super) fn finish_cancel_drain(
        &self,
        owner: OwnerIncarnation,
    ) -> Option<DispatchAuthorization> {
        use provider_session_machines::{
            harness_lifecycle::WorkReply, session_owner::DispatchResult,
        };
        let state = lock(&self.owners).get(&owner)?.clone();
        let (authorization, reply) = lock(&state).cancel_drain_reply.take()?;
        reply.send(WorkReply::Dispatch(DispatchResult::CancelDrainFinished(
            authorization.clone(),
        )));
        Some(authorization)
    }

    pub(super) fn run_events(&self, owner: OwnerIncarnation) -> Option<SessionLifecyclePort> {
        let state = lock(&self.owners).get(&owner)?.clone();
        lock(&state).run_events.clone()
    }

    /// Every flat event this binding reported (replayed, then live), in send order.
    pub(super) fn sent_flat(&self, owner: OwnerIncarnation) -> Vec<SessionEvent> {
        let state = lock(&self.owners)
            .get(&owner)
            .expect("fixture binding")
            .clone();
        lock(&state).sent_flat.clone()
    }

    pub(super) fn settings_used(&self, owner: OwnerIncarnation) -> Vec<SessionGeneration> {
        let state = lock(&self.owners)
            .get(&owner)
            .expect("fixture binding")
            .clone();
        lock(&state).settings_used.clone()
    }
}

impl HarnessOwnerRecovery for ScriptedHarness {
    fn give_up_owner(
        &self,
        incarnation: OwnerIncarnation,
        inputs: &BTreeSet<InputId>,
    ) -> OwnerEvidence {
        let owner = lock(&self.owners).remove(&incarnation);
        let Some(owner) = owner else {
            return inputs
                .iter()
                .map(|input| {
                    (
                        input.clone(),
                        OwnerInputEvidence::NoEvidence { slots: vec![] },
                    )
                })
                .collect();
        };
        let mut state = lock(&owner);
        state.held = None;
        state.active = None;
        state.offered = None;
        for (_, evidence) in &mut state.dispatches {
            if *evidence == SlotEvidence::Offered {
                *evidence = SlotEvidence::Revoked;
            }
        }
        let evidence: OwnerEvidence = inputs
            .iter()
            .map(|input| {
                let slots: Vec<_> = state
                    .dispatches
                    .iter()
                    .filter(|(authorization, _)| authorization.input_id == *input)
                    .cloned()
                    .collect();
                let evidence = if self.controls.work == ScriptedWork::UnavailableRecovery
                    || self.controls.drop_bridge_on_give_up
                {
                    OwnerInputEvidence::NoEvidence { slots: Vec::new() }
                } else if slots.iter().any(|(_, slot)| *slot == SlotEvidence::Taken) {
                    OwnerInputEvidence::Taken { slots }
                } else if slots.is_empty() {
                    OwnerInputEvidence::NeverOffered
                } else {
                    OwnerInputEvidence::Withdrawn { slots }
                };
                (input.clone(), evidence)
            })
            .collect();
        if self.controls.work != ScriptedWork::Complete {
            record(
                &self.journal,
                ScriptObservation::OwnerGivenUp {
                    incarnation,
                    asked: inputs.clone(),
                    evidence: evidence.clone(),
                },
            );
        }
        evidence
    }
}

impl HarnessProvider<OwnerHarnessPayloads> for ScriptedHarness {
    fn bind(
        &self,
        address: OwnerAddress,
        owner_events: Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>,
    ) -> SessionHarnessBinding {
        record(&self.journal, ScriptObservation::Bound(address));
        let state = Arc::new(Mutex::new(BindingState {
            owner_events: Some(owner_events),
            ..BindingState::default()
        }));
        lock(&self.owners).insert(address.incarnation, state.clone());
        Box::new(ScriptedBinding {
            address,
            tasks: self.tasks.clone(),
            journal: self.journal.clone(),
            state,
            replay: self.replay,
            controls: self.controls.clone(),
        })
    }

    fn model_catalogue(
        &self,
        _request: CatalogueRequest,
        reply: LifecycleReply<CatalogueFact>,
    ) -> Result<(), LifecycleRefusal> {
        reply.send(CatalogueFact::Reported(Arc::default()));
        Ok(())
    }
}

struct ScriptedBinding {
    address: OwnerAddress,
    tasks: TaskTracker,
    journal: mpsc::UnboundedSender<ScriptObservation>,
    state: Arc<Mutex<BindingState>>,
    replay: ReplayCapture,
    controls: ScriptControls,
}

#[derive(Default)]
struct BindingState {
    held: Option<OpenAttempt>,
    active: Option<SessionGeneration>,
    settings_used: Vec<SessionGeneration>,
    offered: Option<(DispatchAuthorization, OfferedWorkKind, ReservedWorkReply)>,
    cancel_drain_reply: Option<(DispatchAuthorization, ReservedWorkReply)>,
    dispatches: Vec<(DispatchAuthorization, SlotEvidence)>,
    owner_events: Option<Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>>,
    run_events: Option<SessionLifecyclePort>,
    prompt_reply: Option<(DispatchAuthorization, ReservedWorkReply)>,
    steer_reply: Option<(DispatchAuthorization, ReservedWorkReply)>,
    approval: Option<(ExactTurn, ExternalProviderApprovalContext)>,
    pending_request: Option<loss::PendingRequest>,
    /// The opened session's projection, carried from its load into its live stream.
    projection: Option<acp_client_runtime::acp_projection_fixture::AcpProjectionFixture>,
    sent_flat: Vec<SessionEvent>,
}

impl BindingState {
    fn record_slot(&mut self, authorization: &DispatchAuthorization, slot: SlotEvidence) {
        if let Some((_, current)) = self
            .dispatches
            .iter_mut()
            .find(|(recorded, _)| recorded == authorization)
        {
            *current = slot;
        } else {
            self.dispatches.push((authorization.clone(), slot));
        }
    }
}

impl OwnerHarnessBinding<OwnerHarnessPayloads> for ScriptedBinding {
    fn open(
        &mut self,
        request: OpenRequest,
        reply: LifecycleReply<OpeningFact>,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        match request {
            OpenRequest::Create { owner, attempt, .. } if owner == self.address => {
                lock(&self.state).held = Some(OpenAttempt::Create(attempt));
                record(&self.journal, ScriptObservation::CreateOpened(attempt));
                reply.send(OpeningFact::Created {
                    attempt,
                    session: HarnessSessionId(SCRIPTED_SESSION.into()),
                });
            }
            OpenRequest::Restore {
                owner,
                run,
                session,
                via,
                ..
            } if owner == self.address && session.0 == SCRIPTED_SESSION => {
                let state = self.state.clone();
                let journal = self.journal.clone();
                let capture = self.replay;
                let pause_replay = self.controls.pause_replay.clone();
                let acp_turns = self.controls.acp_turns.clone();
                self.tasks.spawn(async move {
                    let open = async {
                        let readback = RestoreLoadReadback {
                            catalogue: Arc::default(),
                            router_auto_requested: false,
                            mode: RestoredMode::Observed,
                            fast_on: None,
                        };
                        let opening = match via {
                            RestoreVia::Load => {
                                let pause = lock(&pause_replay).take();
                                if let Some(pause) = pause {
                                    let old_capture = PausedReplay {
                                        run,
                                        captured: vec![item_event(REPLAY_TEXTS[0])],
                                        readback,
                                        events,
                                        reply,
                                    };
                                    let _observer_gone = pause.send(old_capture);
                                    std::future::pending::<()>().await;
                                    return;
                                }
                                let history = if let Some(turns) = &acp_turns {
                                    // The production load replay: it recovers each turn and
                                    // keeps events and items in one order.
                                    let (projection, replayed) =
                                        acp_client_runtime::acp_projection_fixture::AcpProjectionFixture::load(
                                            SCRIPTED_SESSION,
                                            Arc::new(acp_provider_adapters::StandardAcpBehavior),
                                            &turns.replay,
                                        )
                                        .expect("the load replays its ACP history");
                                    let mut guard = lock(&state);
                                    guard.projection = Some(projection);
                                    guard.sent_flat.extend(replayed.history.iter().filter_map(
                                        |step| match step {
                                            SessionObservation::Event(event) => {
                                                Some(event.clone())
                                            }
                                            SessionObservation::Item(_) => None,
                                        },
                                    ));
                                    replayed.history
                                } else {
                                    match capture.capture() {
                                        Ok(replay) => replay
                                            .into_iter()
                                            .map(SessionObservation::Event)
                                            .collect(),
                                        Err(failure) => {
                                            record(&journal, ScriptObservation::ReplayLost(run));
                                            reply.send(OpeningFact::RestoreFailed { run, failure });
                                            return;
                                        }
                                    }
                                };
                                if events
                                    .send(SessionLifecycleFact::Replay { run, history })
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                record(&journal, ScriptObservation::Replayed(run));
                                RestoredOpening::Loaded {
                                    readback,
                                    accepted_mode_fallback: None,
                                    replay: ReplayCompleteness::Complete,
                                }
                            }
                            RestoreVia::Resume => RestoredOpening::Resumed {
                                readback,
                                accepted_mode_fallback: None,
                            },
                        };
                        lock(&state).held = Some(OpenAttempt::Restore(run));
                        reply.send(OpeningFact::Restored { run, opening });
                    };
                    tokio::select! {
                        biased;
                        () = retired => {}
                        () = open => {}
                    }
                });
            }
            _ => return Err(LifecycleRefusal::AttemptMismatch),
        }
        Ok(())
    }

    fn configure_created(
        &self,
        attempt: CreateAttempt,
        reply: LifecycleReply<SessionCreatedSetupFact>,
        _retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        require_held(&self.state, OpenAttempt::Create(attempt))?;
        record(&self.journal, ScriptObservation::Configured(attempt));
        reply.send(CreatedSetupFact::Configured {
            attempt,
            report: Box::new(CreatedSetupReport {
                setup: setup_report(),
                catalogue: Arc::default(),
                effective_settings: Default::default(),
                permission_mode: PermissionModeReport::default(),
                router_auto_requested: false,
                keep_fast_off: false,
                failed_setting: None,
            }),
        });
        Ok(())
    }

    fn put_setting_back(
        &self,
        _attempt: SettingAttempt,
        _reserve: &mut dyn FnMut() -> ReplyAdmission<SettingFact>,
    ) -> Result<(), RestoreSettingRefusal> {
        Err(RestoreSettingRefusal::Harness(
            LifecycleRefusal::OperationNotOffered,
        ))
    }

    fn close(
        &self,
        run: RunAttempt<CloseAttempt>,
        reply: LifecycleReply<CloseFact>,
    ) -> Result<(), LifecycleRefusal> {
        if lock(&self.state).active != Some(run.generation) {
            return Err(LifecycleRefusal::RouteUnavailable);
        }
        if self.controls.close_not_offered {
            record(&self.journal, ScriptObservation::CloseNotOffered(run));
            reply.send(CloseFact::NotOffered { run });
        } else {
            record(&self.journal, ScriptObservation::Closed(run));
            reply.send(CloseFact::Closed { run });
        }
        Ok(())
    }

    fn opening_is_held(&self, attempt: OpenAttempt) -> Held {
        match require_held(&self.state, attempt) {
            Ok(()) => Held::Held,
            Err(refusal) => Held::NotHeld(refusal),
        }
    }

    fn accept_settings(
        &self,
        attempt: OpenAttempt,
        _accepted: &AcceptedRunSettings,
    ) -> Result<SetupReport<CapabilityReport, SessionSettings>, LifecycleRefusal> {
        require_held(&self.state, attempt)?;
        Ok(setup_report())
    }

    fn activate(
        &self,
        setup: ActivationSetup,
        _accepted: AcceptedRunSettings,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), ActivationRefusal> {
        let (attempt, run) = match setup {
            ActivationSetup::Created {
                attempt,
                generation,
            } => (OpenAttempt::Create(attempt), generation),
            ActivationSetup::Restored(run) => (OpenAttempt::Restore(run), run.generation),
        };
        {
            let mut state = lock(&self.state);
            if state.held != Some(attempt) {
                return Err(ActivationRefusal::OpeningNotHeld);
            }
            state.held = None;
            if self
                .controls
                .refuse_next_activation
                .swap(false, Ordering::SeqCst)
            {
                let reason = ActivationRefusal::OpeningNotHeld;
                record(
                    &self.journal,
                    ScriptObservation::ActivationRefused(setup, reason),
                );
                return Err(reason);
            }
            state.active = Some(run);
            state.run_events = Some(events.clone());
        }
        record(&self.journal, ScriptObservation::Activated(setup));
        // The live updates continue the projection the load opened, as the ACP reader does.
        let live =
            self.controls.acp_turns.as_ref().map(|turns| {
                let mut guard = lock(&self.state);
                let mut projection = guard.projection.take().unwrap_or_else(acp_projection);
                for update in &turns.live {
                    projection
                        .observe(update)
                        .expect("live ACP update projects");
                }
                projection.finish_turn().expect("live items finish");
                let facts = projection.take_live(run, None);
                for fact in &facts {
                    if let SessionLifecycleFact::StreamFlush { observations, .. } = fact {
                        guard
                            .sent_flat
                            .extend(observations.iter().filter_map(
                                |observation| match observation {
                                    SessionObservation::Event(event) => Some(event.clone()),
                                    SessionObservation::Item(_) => None,
                                },
                            ));
                    }
                }
                guard.projection = Some(projection);
                facts
            });
        let journal = self.journal.clone();
        self.tasks.spawn(async move {
            let stream = async {
                let view = SkillView::Available {
                    skills: vec![],
                    errors: vec![],
                };
                if events
                    .send(SessionLifecycleFact::SkillView { run, view })
                    .await
                    .is_err()
                {
                    return;
                }
                record(&journal, ScriptObservation::SkillsReported);
                let Some(live) = live else {
                    if events
                        .send(SessionLifecycleFact::StreamFlush {
                            run,
                            turn: StreamTurn::Observed(None),
                            observations: vec![SessionObservation::Event(item_event(LIVE_TEXT))],
                        })
                        .await
                        .is_ok()
                    {
                        record(&journal, ScriptObservation::LiveReported);
                    }
                    return;
                };
                for fact in live {
                    if events.send(fact).await.is_err() {
                        return;
                    }
                }
                record(&journal, ScriptObservation::LiveReported);
            };
            tokio::select! {
                biased;
                () = retired => {}
                () = stream => {}
            }
        });
        Ok(())
    }

    fn use_settings(&self, generation: SessionGeneration, _accepted: AcceptedRunSettings) {
        lock(&self.state).settings_used.push(generation);
    }

    fn admit_again(&self, _run: RunAttempt<CloseAttempt>) {}

    fn retire(&self, generation: SessionGeneration) {
        let mut state = lock(&self.state);
        if state.active == Some(generation) {
            state.active = None;
        }
        if matches!(state.held, Some(OpenAttempt::Restore(run)) if run.generation == generation) {
            state.held = None;
        }
        record(&self.journal, ScriptObservation::Retired(generation));
    }

    fn set_scope(&self, _change: TurnMembership) {}
}

struct ScriptedApprovalLease;
impl ApprovalLease for ScriptedApprovalLease {}

impl ApprovalLeaseBinding<ExternalProviderApprovalContext> for ScriptedBinding {
    fn install_approval_lease_before_offer(
        &self,
        turn: ExactTurn,
        mut context: ExternalProviderApprovalContext,
    ) -> Result<Box<dyn ApprovalLease>, BeforeOfferApprovalLeaseRefusal> {
        let lease = self
            .install_lease(turn)
            .map_err(BeforeOfferApprovalLeaseRefusal)?;
        if let Some(policy) = &self.controls.policy {
            policy.bind_owner_scope(&mut context, turn);
            lock(&self.state).approval = Some((turn, context));
        }
        Ok(lease)
    }

    fn install_approval_lease_for_observed_turn(
        &self,
        turn: ExactTurn,
        context: ExternalProviderApprovalContext,
    ) -> Result<Box<dyn ApprovalLease>, ObservedTurnApprovalLeaseRefusal> {
        if self.controls.work == ScriptedWork::RefuseObservedLease {
            record(
                &self.journal,
                ScriptObservation::ObservedLeaseRefused {
                    turn,
                    operation: context.operation_id,
                },
            );
            return Err(ObservedTurnApprovalLeaseRefusal(
                ApprovalLeaseRefusalReason::AlreadyActive,
            ));
        }
        self.install_lease(turn)
            .map_err(ObservedTurnApprovalLeaseRefusal)
    }
}

impl ScriptedBinding {
    fn install_lease(
        &self,
        turn: ExactTurn,
    ) -> Result<Box<dyn ApprovalLease>, ApprovalLeaseRefusalReason> {
        if turn.run.incarnation == self.address.incarnation
            && lock(&self.state).active == Some(turn.run.generation)
        {
            Ok(Box::new(ScriptedApprovalLease))
        } else {
            Err(ApprovalLeaseRefusalReason::ContextUnavailable)
        }
    }
}

fn setup_report() -> SetupReport<CapabilityReport, SessionSettings> {
    SetupReport {
        capabilities: CapabilityReport {
            load: true,
            resume: true,
            close: true,
            ..Default::default()
        },
        settings: SessionSettings::default(),
        observed: Default::default(),
    }
}

pub(super) fn item_event(text: &str) -> SessionEvent {
    SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: Uuid::now_v7().to_string(),
            kind: SessionItemKind::AgentMessage,
            text: Some(text.into()),
        },
    }
}

pub(super) async fn send_activity(
    events: &SessionLifecyclePort,
    run: SessionGeneration,
    activity: ObservedRunActivity,
) {
    events
        .send(SessionLifecycleFact::ObservedActivity { run, activity })
        .await
        .expect("the exact live run admits the observed activity");
}

pub(super) async fn replay_after_stream_marker(
    hub: &switchboard_session_events::ProviderSessionEventHub,
    board: &message_board::SessionRef,
    events: &SessionLifecyclePort,
    run: SessionGeneration,
) -> SessionEventAttachment {
    let mut attachment = hub
        .attach_loaded_live(board)
        .await
        .expect("watch the live hub");
    let marker = Uuid::now_v7().to_string();
    events
        .send(SessionLifecycleFact::StreamFlush {
            run,
            turn: StreamTurn::Observed(None),
            observations: vec![SessionObservation::Event(item_event(&marker))],
        })
        .await
        .expect("send a stream marker behind the observations");
    loop {
        match attachment
            .receiver
            .recv()
            .await
            .expect("observe the stream marker")
        {
            HubEvent {
                event: SessionEvent::ItemStarted { item },
                ..
            } if item.text.as_deref() == Some(marker.as_str()) => break,
            HubEvent {
                event: SessionEvent::ResyncRequired { .. },
                ..
            } => panic!("the owner unexpectedly rebased the hub before the marker"),
            _ => {}
        }
    }
    hub.attach_loaded_live(board)
        .await
        .expect("read the hub after the stream marker")
}

fn require_held(state: &Mutex<BindingState>, attempt: OpenAttempt) -> Result<(), LifecycleRefusal> {
    if lock(state).held == Some(attempt) {
        Ok(())
    } else {
        Err(LifecycleRefusal::OpeningNotHeld)
    }
}

fn record(journal: &mpsc::UnboundedSender<ScriptObservation>, fact: ScriptObservation) {
    let _test_ended = journal.send(fact);
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().expect("scripted harness state")
}
