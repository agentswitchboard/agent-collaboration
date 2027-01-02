#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A broken test fixture must fail the calling test"
)]
//! A second harness used to drive the production session owner in tests.

#[path = "session_owner_scripted_harness_loss_test_support.rs"]
mod loss;
#[path = "session_owner_scripted_harness_work_test_support.rs"]
mod work;
pub use loss::{PolicySignal, refuse_session_request};
pub use work::{assert_pending, assert_prompt_end, exact_prompt_offer, exact_prompt_take};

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

pub const SCRIPTED_SESSION: &str = "scripted-session";
pub const REPLAY_TEXTS: [&str; 2] = ["first saved item", "second saved item"];
pub const LIVE_TEXT: &str = "first live item";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScriptObservation {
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

pub struct ScriptedHarness {
    tasks: TaskTracker,
    journal: mpsc::UnboundedSender<ScriptObservation>,
    replay: ReplayCapture,
    owners: Mutex<BTreeMap<OwnerIncarnation, Arc<Mutex<BindingState>>>>,
    controls: ScriptControls,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScriptedWork {
    #[default]
    Complete,
    UnavailableRecovery,
    HoldPromptReply,
    ReceivedOnly,
    CoalescePromptAndSteer,
    RefuseObservedLease,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OfferedWorkKind {
    Prompt,
    Steer,
    Setting,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScriptedSetting {
    #[default]
    Unavailable,
    UnknownReply,
    ConfirmedReply(&'static str),
}

#[derive(Clone, Default)]
pub struct ScriptControls {
    pub additional_session: Option<&'static str>,
    pub setting: ScriptedSetting,
    pub close_not_offered: bool,
    pub hold_cancel_drain: bool,
    pub drop_bridge_on_give_up: bool,
    pub work: ScriptedWork,
    pub hold_next_prompt_take: Arc<AtomicBool>,
    pub refuse_next_activation: Arc<AtomicBool>,
    pub pause_replay: Arc<Mutex<Option<oneshot::Sender<PausedReplay>>>>,
    pub policy: Option<
        Arc<dyn provider_session_machines::session_owner::RequestPolicy<HostRequestPayloads>>,
    >,
    pub history: Option<Arc<dyn ScriptHistory>>,
}

pub trait ScriptHistory: Send + Sync {
    fn load(&self) -> (Box<dyn LiveProjection>, Vec<SessionObservation>);
    fn fresh(&self) -> Box<dyn LiveProjection>;
}

pub trait LiveProjection: Send {
    fn activate(&mut self, run: SessionGeneration) -> Vec<SessionLifecycleFact>;
}

pub struct PausedReplay {
    pub run: RunAttempt<LoadAttempt>,
    pub captured: Vec<SessionEvent>,
    readback: RestoreLoadReadback,
    events: SessionLifecyclePort,
    reply: LifecycleReply<OpeningFact>,
}

impl PausedReplay {
    /// Finish the old capture and deliberately send its original reply after retirement.
    pub async fn complete_late(mut self) -> Result<(), EventRefusal> {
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
pub enum ReplayCapture {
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
    pub fn new(
        tasks: TaskTracker,
        replay: ReplayCapture,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<ScriptObservation>) {
        Self::with_controls(tasks, replay, ScriptControls::default())
    }

    pub fn with_controls(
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

    pub fn owner_events(
        &self,
        owner: OwnerIncarnation,
    ) -> Option<Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>> {
        let state = lock(&self.owners).get(&owner)?.clone();
        lock(&state).owner_events.clone()
    }

    pub fn take_prompt_reply(
        &self,
        owner: OwnerIncarnation,
    ) -> Option<(DispatchAuthorization, ReservedWorkReply)> {
        let state = lock(&self.owners).get(&owner)?.clone();
        lock(&state).prompt_reply.take()
    }

    pub fn finish_prompt(&self, owner: OwnerIncarnation) -> Option<DispatchAuthorization> {
        let (authorization, reply) = self.take_prompt_reply(owner)?;
        work::finish_prompt(authorization.clone(), reply);
        Some(authorization)
    }

    /// Ends the held prompt with this answer in place of the scripted one.
    pub fn finish_prompt_as(
        &self,
        owner: OwnerIncarnation,
        outcome: provider_session_machines::session_owner::WireOutcome<
            provider_session_machines::session_owner::PromptCompletion,
        >,
    ) -> Option<DispatchAuthorization> {
        let (authorization, reply) = self.take_prompt_reply(owner)?;
        work::finish_prompt_as(authorization.clone(), reply, outcome);
        Some(authorization)
    }

    pub fn finish_cancel_drain(&self, owner: OwnerIncarnation) -> Option<DispatchAuthorization> {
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

    pub fn run_events(&self, owner: OwnerIncarnation) -> Option<SessionLifecyclePort> {
        let state = lock(&self.owners).get(&owner)?.clone();
        lock(&state).run_events.clone()
    }

    /// Every flat event this binding reported (replayed, then live), in send order.
    pub fn sent_flat(&self, owner: OwnerIncarnation) -> Vec<SessionEvent> {
        let state = lock(&self.owners)
            .get(&owner)
            .expect("fixture binding")
            .clone();
        lock(&state).sent_flat.clone()
    }

    pub fn settings_used(&self, owner: OwnerIncarnation) -> Vec<SessionGeneration> {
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
    projection: Option<Box<dyn LiveProjection>>,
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

#[path = "scripted_lifecycle.rs"]
mod lifecycle;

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
            queue: Some(session_event_model::QueueSupport {
                kind: session_event_model::QueueCapability::Router,
                can_cancel: true,
            }),
            ..Default::default()
        },
        settings: SessionSettings::default(),
        observed: Default::default(),
    }
}

pub fn item_event(text: &str) -> SessionEvent {
    SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: Uuid::now_v7().to_string(),
            kind: SessionItemKind::AgentMessage,
            text: Some(text.into()),
        },
    }
}

pub async fn send_activity(
    events: &SessionLifecyclePort,
    run: SessionGeneration,
    activity: ObservedRunActivity,
) {
    events
        .send(SessionLifecycleFact::ObservedActivity { run, activity })
        .await
        .expect("the exact live run admits the observed activity");
}

pub async fn replay_after_stream_marker(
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
