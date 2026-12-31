//! Execute fixture effects with the production ACP writer and stream reader.

#[path = "acp_owner_fixture_ports_session.rs"]
mod session_ports;

use super::{FixtureState, lock};
use acp_client_runtime::{
    AcpRequestPayloads, OwnerApprovalBindings, OwnerApprovalLease,
    ProviderPromptDispatchObservation, SessionEventSink,
    acp_transport::TransportRun,
    owner_acp_binding::OwnerAcpBinding,
    owner_session_open::{OwnerOpenedSession, OwnerSessionOpenSetup},
    owner_session_setting::OwnerSettingWirePlan,
    owner_session_stream::ReplayedSessionFacts,
    owner_wire::OwnerAcpWire,
};
use futures_util::FutureExt as _;
use provider_session_machines::session_owner::{
    ActivationRefusal, AuthorizedWork, CreatedSessionFacts, DispatchAuthorization, DispatchResult,
    ObservationCause, ObservedSetting, OwnerAddress, OwnerEvent, OwnerInput, OwnerSetting,
    PreparationStage, PublicationBatch, PublicationFact, PublicationResult, RestoreFailure,
    RestoreLoadReadback, RestorePreparation, RunAttempt, SessionPublication, SessionWireResult,
    SettingEvidence, SteerOrigin, WireOutcome,
};
use provider_session_machines::{
    ProviderSettingsCatalog, SessionGeneration,
    session_lifecycle_machine::{LoadAttempt, RestoreVia},
    session_turn_machine::TurnId,
};
use session_event_model::{SessionEvent, SessionItem, SessionItemKind, SessionState, SkillView};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use switchboard_harness_contracts::{
    HarnessBinding, RefusedWorkMove, ReplyAdmission, ReservedWorkReply, SettingOffer,
    SteerIdlePolicy,
};
use switchboard_harness_controller::session_owner_task::{OwnerCompletionPort, OwnerTaskError};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

struct OpenedRestore {
    opened: OwnerOpenedSession,
    generation: SessionGeneration,
    replay: ReplayedSessionFacts,
    fallback: Option<String>,
}

pub(super) struct FixturePorts<P: AcpRequestPayloads> {
    id: String,
    shared: Arc<Mutex<FixtureState<P>>>,
    wire: Arc<OwnerAcpWire>,
    approvals: OwnerApprovalBindings<P>,
    work_binding: OwnerAcpBinding<P>,
    sink: Arc<dyn SessionEventSink>,
    stop: CancellationToken,
    created: Option<(OwnerOpenedSession, CreatedSessionFacts)>,
    restores: Arc<Mutex<HashMap<LoadAttempt, OpenedRestore>>>,
    restored_skills: Option<(RunAttempt<LoadAttempt>, SkillView)>,
    readers: HashMap<SessionGeneration, CancellationToken>,
    active_approval: Option<(TurnId, OwnerApprovalLease<P>)>,
}

impl<P: AcpRequestPayloads> FixturePorts<P> {
    pub(super) fn new(
        id: String,
        shared: Arc<Mutex<FixtureState<P>>>,
        wire: Arc<OwnerAcpWire>,
        approvals: OwnerApprovalBindings<P>,
        sink: Arc<dyn SessionEventSink>,
        stop: CancellationToken,
        created: Option<(OwnerOpenedSession, CreatedSessionFacts)>,
    ) -> Self {
        let tasks = TaskTracker::new();
        let work_binding = OwnerAcpBinding::new(wire.clone(), id.clone(), approvals.clone(), tasks);
        Self {
            id,
            shared,
            wire,
            approvals,
            work_binding,
            sink,
            stop,
            created,
            restores: Arc::default(),
            restored_skills: None,
            readers: HashMap::new(),
            active_approval: None,
        }
    }

    fn transport_run(address: OwnerAddress, generation: SessionGeneration) -> TransportRun {
        TransportRun {
            incarnation: address.incarnation,
            generation,
        }
    }

    fn attach_reader(
        &mut self,
        address: OwnerAddress,
        generation: SessionGeneration,
        opened: OwnerOpenedSession,
        completions: &OwnerCompletionPort,
    ) -> Result<(), ActivationRefusal> {
        let run = Self::transport_run(address, generation);
        if !self.wire.activate_route(run) {
            return Err(ActivationRefusal::RouteUnavailable);
        }
        {
            let mut shared = lock(&self.shared);
            shared.capabilities = opened.capabilities().clone();
        }
        let retired = self
            .readers
            .entry(generation)
            .or_insert_with(|| self.stop.child_token())
            .clone();
        let target = super::super::stream_completions::stream_target(
            address,
            run,
            self.wire.clone(),
            completions.clone(),
            retired.clone(),
        );
        let completions = completions.clone();
        tokio::spawn(async move {
            if opened.read_stream(target).await.is_err() {
                let _retired = completions
                    .send_stream(address, OwnerEvent::RunLost(generation), &retired)
                    .await;
            }
        });
        Ok(())
    }

    fn restore(
        &mut self,
        address: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
        via: RestoreVia,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let completion = completions.reserve(address)?;
        let Some((cwd, setup)) = lock(&self.shared).restores.remove(&run.attempt) else {
            return Ok(Some(OwnerEvent::Wire(SessionWireResult::RestoreFailed {
                run,
                failure: RestoreFailure::LocalPrerequisite {
                    stage: PreparationStage::SavedSetup,
                },
            })));
        };
        let route = Self::transport_run(address, run.generation);
        self.wire.open_route(route, self.id.clone());
        let Ok(receipt) = self.wire.restore(
            route,
            run.attempt,
            self.id.clone(),
            via,
            OwnerSessionOpenSetup {
                requested_access: None,
                cwd,
                work_roots: setup.work_roots,
                scratch_folder: setup.scratch_folder,
                mcp_session_auth: None,
            },
        ) else {
            return Ok(Some(OwnerEvent::Wire(SessionWireResult::RestoreFailed {
                run,
                failure: RestoreFailure::Disconnected,
            })));
        };
        let restores = self.restores.clone();
        let retired = self.stop.child_token();
        self.readers.insert(run.generation, retired.clone());
        tokio::spawn(async move {
            let receipt = tokio::select! {
                biased;
                () = retired.cancelled() => return,
                receipt = receipt => receipt,
            };
            let event = match receipt {
                Ok(Ok(mut opened)) => match opened.prepare_replay() {
                    Ok(replay) => {
                        let completeness = (via == RestoreVia::Load).then_some(replay.completeness);
                        let planned = opened.restore_setting_plan(
                            setup.requested_mode.as_deref(),
                            None,
                            None,
                        );
                        let catalogue = Arc::new(opened.catalog().clone());
                        lock(&restores).insert(
                            run.attempt,
                            OpenedRestore {
                                opened,
                                generation: run.generation,
                                replay,
                                fallback: planned.accepted_mode_fallback,
                            },
                        );
                        SessionWireResult::Restore {
                            run,
                            replay: completeness,
                            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                                model: None,
                                effort: None,
                                fast_fallback_application: None,
                                catalogue,
                                router_auto_requested: setup.requested_mode.as_deref()
                                    == Some(acp_client_runtime::AUTO_PERMISSION_MODE),
                                mode: planned.mode,
                                fast_on: planned.fast_off,
                            }),
                        }
                    }
                    Err(_) => SessionWireResult::RestoreFailed {
                        run,
                        failure: RestoreFailure::LocalPrerequisite {
                            stage: PreparationStage::Route,
                        },
                    },
                },
                Ok(Err(error)) => SessionWireResult::RestoreFailed {
                    run,
                    failure: error
                        .coded_wire_failure()
                        .map_or(RestoreFailure::Disconnected, RestoreFailure::from_coded),
                },
                _ => SessionWireResult::RestoreFailed {
                    run,
                    failure: RestoreFailure::Disconnected,
                },
            };
            completion.send(OwnerEvent::Wire(event));
        });
        Ok(None)
    }

    fn authorize(
        &mut self,
        address: OwnerAddress,
        authorization: DispatchAuthorization,
        work: AuthorizedWork,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let offered = match work {
            AuthorizedWork::Prompt(input) => {
                let pair = lock(&self.shared)
                    .inputs
                    .get(&input.input)
                    .map(|stored| (stored.content.clone(), stored.context.clone()));
                if let Some((content, context)) = pair {
                    if let Some(context) = context {
                        let installed = self.approvals.install(
                            self.id.clone(),
                            Self::transport_run(address, input.generation),
                            input.turn,
                            context.clone(),
                        );
                        let Ok(lease) = installed else {
                            return Ok(Some(OwnerEvent::Dispatch(
                                DispatchResult::DefinitelyUnsent(authorization),
                            )));
                        };
                        self.active_approval = Some((input.turn, lease));
                        lock(&self.shared).active_context = Some((input.turn, context));
                    }
                    self.work_binding.offer_prompt(
                        authorization.clone(),
                        input.turn,
                        content.as_harness_content(),
                        reserve_fixture_work_reply(completions, address)?,
                    )
                } else {
                    return Ok(Some(OwnerEvent::Dispatch(
                        DispatchResult::DefinitelyUnsent(authorization),
                    )));
                }
            }
            AuthorizedWork::Steer { input, origin } => {
                let content = lock(&self.shared)
                    .inputs
                    .get(&input.input)
                    .map(|stored| stored.content.clone());
                if let Some(content) = content {
                    self.work_binding.offer_steer(
                        authorization.clone(),
                        content.as_harness_content(),
                        match origin {
                            SteerOrigin::Auto => SteerIdlePolicy::AllowOwnerPrompt,
                            SteerOrigin::Named | SteerOrigin::Notice => SteerIdlePolicy::Refuse,
                        },
                        reserve_fixture_work_reply(completions, address)?,
                    )
                } else {
                    return Ok(Some(OwnerEvent::Dispatch(
                        DispatchResult::DefinitelyUnsent(authorization),
                    )));
                }
            }
            AuthorizedWork::Cancel(_) => return Err(OwnerTaskError::ExecutorStopped),
            AuthorizedWork::Setting { setting, value, .. } => {
                match self.work_binding.offer_setting(
                    authorization.clone(),
                    setting.kind,
                    value,
                    reserve_fixture_work_reply(completions, address)?,
                ) {
                    Ok(SettingOffer::Settled(outcome)) => {
                        return Ok(Some(OwnerEvent::Dispatch(outcome)));
                    }
                    Ok(SettingOffer::Offered) => Ok(()),
                    Err(refusal) => Err(refusal),
                }
            }
        };
        if let Err(refusal) = offered {
            let result = if refusal.valid_moves().contains(&RefusedWorkMove::TakeBack) {
                self.revoke_work(authorization)
            } else {
                DispatchResult::DefinitelyUnsent(authorization)
            };
            return Ok(Some(OwnerEvent::Dispatch(result)));
        }
        Ok(self
            .work_binding
            .hand_over(&authorization, &mut || true)
            .ok()
            .map(OwnerEvent::Dispatch))
    }

    fn revoke_work(&mut self, authorization: DispatchAuthorization) -> DispatchResult {
        self.work_binding
            .take_back(&authorization)
            .unwrap_or(DispatchResult::Revoked(authorization))
    }

    fn restore_setting(
        &self,
        address: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        value: String,
        catalogue: &ProviderSettingsCatalog,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let pending = lock(&self.restores);
        let opened = pending
            .get(&run.attempt)
            .ok_or(OwnerTaskError::ExecutorStopped)?;
        let plan = OwnerSettingWirePlan::from_catalog(
            self.id.clone(),
            catalogue,
            setting.kind,
            value,
            opened.fallback.clone(),
        );
        let completion = completions.reserve(address)?;
        match plan {
            Ok(plan) => {
                let _sent =
                    self.wire
                        .reapply_lifecycle_setting(address.incarnation, run, setting, plan, completion.map(provider_session_machines::harness_lifecycle::owner_event_for_restore_setting));
                Ok(None)
            }
            Err(_) => {
                let event = if setting.kind == provider_session_machines::ProviderSettingKind::Fast
                {
                    OwnerEvent::Prepare(RestorePreparation::FastOff {
                        run,
                        setting,
                        catalogue: None,
                        observation: SettingEvidence {
                            value: ObservedSetting::Unknown,
                            cause: Some(ObservationCause::NotOffered),
                        },
                    })
                } else {
                    OwnerEvent::Wire(SessionWireResult::RestoreMode {
                        run, setting, outcome: provider_session_machines::session_owner::RestoreModeOutcome::Unconfirmed, catalogue: None,
                    })
                };
                Ok(Some(event))
            }
        }
    }

    fn publish_live(
        &self,
        fact: SessionPublication,
    ) -> Result<(), acp_client_runtime::EventSinkClosed> {
        let (run, event) = match fact {
            SessionPublication::ActivityObserved {
                generation,
                running,
            } => (
                generation,
                SessionEvent::StateChanged {
                    state: if running {
                        SessionState::Running
                    } else {
                        SessionState::Idle
                    },
                },
            ),
            SessionPublication::Created(run) => (
                run,
                SessionEvent::StateChanged {
                    state: SessionState::Idle,
                },
            ),
            SessionPublication::Activated { run, .. } => (
                run.generation,
                SessionEvent::StateChanged {
                    state: SessionState::Idle,
                },
            ),
            SessionPublication::Closed(run) | SessionPublication::Unloaded(run) => (
                run,
                SessionEvent::StateChanged {
                    state: SessionState::Unloaded,
                },
            ),
            SessionPublication::TurnStarted {
                generation,
                turn,
                input,
            } => (
                generation,
                SessionEvent::TurnStarted {
                    turn_id: turn.0.to_string(),
                    input_id: input,
                },
            ),
            SessionPublication::TurnEnded {
                generation,
                turn,
                outcome,
                ..
            }
            | SessionPublication::PreviousTurnEnded {
                generation,
                turn,
                outcome,
            } => (
                generation,
                SessionEvent::TurnEnded {
                    turn_id: turn.0.to_string(),
                    outcome,
                },
            ),
            SessionPublication::SettingObserved { .. } => return Ok(()),
        };
        self.sink.publish_in(&self.id, run, event).map(|_| ())
    }

    fn publish(&mut self, address: OwnerAddress, batch: PublicationBatch) -> OwnerEvent {
        let (id, facts) = match batch {
            PublicationBatch::Commit { id, facts } => (id, facts),
            PublicationBatch::Rebase { id, .. } => {
                return OwnerEvent::Publication(PublicationResult::Applied(id));
            }
        };
        for fact in &facts {
            if let PublicationFact::Settings {
                run,
                accepted: Some(accepted),
                ..
            } = fact
            {
                self.wire
                    .publish_run_settings(Self::transport_run(address, *run), accepted.clone());
            }
        }
        let applied = facts.into_iter().try_for_each(|fact| match fact {
            PublicationFact::PartialReplayBoundary(_) | PublicationFact::ReplayBoundary(_) => self
                .sink
                .begin_history_replay(&self.id)
                .now_or_never()
                .unwrap_or(Err(acp_client_runtime::HistoryReplayUnavailable))
                .map_err(|_| acp_client_runtime::EventSinkClosed),
            PublicationFact::HistoryUnavailable(_) => Ok(()),
            PublicationFact::Replay { run, event } => self
                .sink
                .publish_in(&self.id, run.generation, event)
                .map(|_| ()),
            PublicationFact::Stream { run, event } => {
                self.sink.publish_in(&self.id, run, event).map(|_| ())
            }
            PublicationFact::ReplayItem { fact, .. } | PublicationFact::StreamItem { fact, .. } => {
                self.sink.publish_typed_item(&self.id, fact)
            }
            PublicationFact::Capabilities { run, report } => self
                .sink
                .publish_in(
                    &self.id,
                    run,
                    SessionEvent::CapabilitiesChanged {
                        capabilities: report,
                    },
                )
                .map(|_| ()),
            PublicationFact::Settings { run, settings, .. } => self
                .sink
                .publish_in(&self.id, run, SessionEvent::SettingsChanged { settings })
                .map(|_| ()),
            PublicationFact::Skills { view, .. } => self.sink.publish_skill_view(&self.id, view),
            PublicationFact::Live(fact) => {
                if let SessionPublication::Activated { run, .. } = &fact
                    && self
                        .restored_skills
                        .as_ref()
                        .is_some_and(|(attempt, _)| attempt == run)
                    && let Some((_, skills)) = self.restored_skills.take()
                {
                    self.sink.publish_skill_view(&self.id, skills)?;
                }
                self.publish_live(fact)
            }
        });
        OwnerEvent::Publication(if applied.is_ok() {
            PublicationResult::Applied(id)
        } else {
            PublicationResult::Refused(id)
        })
    }

    fn submit_item(&self, input: OwnerInput, accepted: bool) -> Option<OwnerEvent> {
        let mut state = lock(&self.shared);
        let payload = state.inputs.get_mut(&input.input)?;
        if accepted && let Some(notice) = payload.dispatch.take() {
            let _receiver_gone = notice.send(ProviderPromptDispatchObservation::Submitted);
        }
        let text = payload.content.submitted_text()?.to_owned();
        Some(OwnerEvent::SubmittedInput {
            input,
            item: SessionItem {
                item_id: Uuid::now_v7().to_string(),
                kind: SessionItemKind::UserMessage,
                text: Some(text),
            },
        })
    }
}

fn reserve_fixture_work_reply(
    completions: &OwnerCompletionPort,
    address: OwnerAddress,
) -> Result<ReservedWorkReply, OwnerTaskError> {
    match completions.reserve_work_reply(address) {
        ReplyAdmission::Reserved(reply) => Ok(reply),
        ReplyAdmission::OwnerStopped => Err(OwnerTaskError::ExecutorStopped),
    }
}
