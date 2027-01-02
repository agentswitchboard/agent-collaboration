//! `SessionOwnerPorts` execution wiring for `FixturePorts`.

use std::collections::BTreeMap;

use super::{FixturePorts, lock};
use acp_client_runtime::{AcpRequestPayloads, ProviderPromptDispatchObservation};
use provider_session_machines::session_owner::{
    ActivationRefusal, CreateProgress, DispatchResult, EffectOutcome, OwnerAddress, OwnerEffect,
    OwnerEvent, RemoteEffect, RestorePreparation, SessionOwnerReply, SessionStoreRequest,
    SessionStoreResult, SessionWireRequest, SessionWireResult, TurnMembership,
};
use switchboard_harness_contracts::{
    CancelDrainStart, CancelDrainWait, CancelReservationRefusal, HarnessBinding, LoadAttempt,
    RunAttempt,
};
use switchboard_harness_controller::session_owner_task::{
    OwnerCompletionPort, OwnerTaskError, SessionOwnerPorts,
};

impl<P: AcpRequestPayloads> SessionOwnerPorts for FixturePorts<P> {
    fn silent_restore_message(
        &self,
        owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
    ) -> Option<&'static str> {
        self.wire
            .silent_restore_message(Self::transport_run(owner, run.generation), run.attempt)
    }

    fn execute(
        &mut self,
        address: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        _caller_wakes: &mut switchboard_harness_controller::session_owner_task::OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        match effect {
            OwnerEffect::ReleaseObservedTurnApprovalLease { .. } => Ok(None),
            OwnerEffect::InstallObservedTurnApprovalLease { .. }
            | OwnerEffect::RecordProviderSessionReset { .. }
            | OwnerEffect::RecordDeliveryEvidence(_) => Err(OwnerTaskError::ExecutorStopped),
            OwnerEffect::Wire(SessionWireRequest::Create { operation }) => {
                Ok(Some(OwnerEvent::Create(CreateProgress::ProviderId {
                    operation,
                    provider_id: self.id.clone(),
                })))
            }
            OwnerEffect::AdoptProviderId { operation, .. } => {
                let (_, facts) = self
                    .created
                    .as_ref()
                    .ok_or(OwnerTaskError::ExecutorStopped)?;
                Ok(Some(OwnerEvent::Create(CreateProgress::Configured {
                    operation,
                    facts: Box::new(facts.clone()),
                })))
            }
            OwnerEffect::ActivateCreated {
                operation,
                generation,
                facts,
            } => {
                let (opened, _) = self.created.take().ok_or(OwnerTaskError::ExecutorStopped)?;
                self.wire
                    .open_route(Self::transport_run(address, generation), self.id.clone());
                let progress = match self.attach_reader(address, generation, opened, completions) {
                    Ok(()) => CreateProgress::Activated { operation, facts },
                    Err(_) => CreateProgress::Failed {
                        operation,
                        remote: RemoteEffect::Applied,
                    },
                };
                Ok(Some(OwnerEvent::Create(progress)))
            }
            OwnerEffect::Wire(SessionWireRequest::Restore { run, via }) => {
                self.restore(address, run, via, completions)
            }
            OwnerEffect::Wire(SessionWireRequest::RestoreModel {
                run,
                setting,
                value,
                catalogue,
            })
            | OwnerEffect::Wire(SessionWireRequest::RestoreEffort {
                run,
                setting,
                value,
                catalogue,
            })
            | OwnerEffect::Wire(SessionWireRequest::RestoreMode {
                run,
                setting,
                value,
                catalogue,
            }) => self.restore_setting(address, run, setting, value.0, &catalogue, completions),
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff {
                run,
                setting,
                catalogue,
            }) => {
                self.restore_setting(address, run, setting, "off".into(), &catalogue, completions)
            }
            OwnerEffect::Wire(SessionWireRequest::Close(run)) => {
                if self
                    .wire
                    .enqueue_lifecycle_close(
                        address.incarnation,
                        run,
                        self.id.clone(),
                        completions.reserve(address)?.map(
                            provider_session_machines::harness_lifecycle::owner_event_for_close,
                        ),
                    )
                    .is_ok()
                {
                    Ok(None)
                } else {
                    Ok(Some(OwnerEvent::Wire(SessionWireResult::CloseNotSent(run))))
                }
            }
            OwnerEffect::Store(request) => Ok(Some(OwnerEvent::Store(match request {
                SessionStoreRequest::ReadRestoreSetup(run) => SessionStoreResult::RestoreSetup {
                    run,
                    outcome: EffectOutcome::Applied,
                },
                SessionStoreRequest::MarkDispatch(
                    provider_session_machines::session_owner::TurnDispatchMark { input, .. },
                )
                | SessionStoreRequest::MarkQueuedDispatch(input) => {
                    let completion = completions.reserve(address)?;
                    tokio::spawn(async move {
                        acp_client_runtime::sim_points::reach(
                            acp_client_runtime::sim_points::ClientSimPoint::DispatchMarkOffered,
                        )
                        .await;
                        completion.send(OwnerEvent::Store(SessionStoreResult::Dispatch {
                            input,
                            outcome: EffectOutcome::Applied,
                        }));
                    });
                    return Ok(None);
                }
                SessionStoreRequest::MarkSteerDispatch(input) => {
                    SessionStoreResult::SteerDispatch {
                        input,
                        outcome: EffectOutcome::Applied,
                    }
                }
                SessionStoreRequest::UndoDispatch(input) => SessionStoreResult::UndoDispatch {
                    input,
                    outcome: EffectOutcome::Applied,
                },
                SessionStoreRequest::ReconcileLateCancelledPrompt(input) => {
                    SessionStoreResult::LateCancelledPromptReconciled {
                        input,
                        outcome: EffectOutcome::Applied,
                    }
                }
                SessionStoreRequest::RecordConfirmedSetting { setting, .. } => {
                    SessionStoreResult::ConfirmedSetting {
                        setting,
                        outcome: EffectOutcome::Applied,
                    }
                }
                SessionStoreRequest::RecordTerminal { write, .. } => SessionStoreResult::Terminal {
                    write,
                    outcome: EffectOutcome::Applied,
                },
            }))),
            OwnerEffect::PrepareRoute(run) => {
                let pending = lock(&self.restores);
                let opened = pending
                    .get(&run.attempt)
                    .ok_or(OwnerTaskError::ExecutorStopped)?;
                let preparation = completions.reserve(address)?;
                let history = opened.replay.history.clone();
                preparation.send(OwnerEvent::Prepare(RestorePreparation::RouteReady(run)));
                Ok(Some(OwnerEvent::Replay { run, history }))
            }
            OwnerEffect::PrepareHost { run, catalogue, .. } => {
                let mut pending = lock(&self.restores);
                let opened = pending
                    .get_mut(&run.attempt)
                    .ok_or(OwnerTaskError::ExecutorStopped)?;
                opened.opened.accept_restore_catalogue(&catalogue);
                Ok(Some(OwnerEvent::Prepare(RestorePreparation::HostReady {
                    run,
                    capabilities: opened.opened.capabilities().to_session_model(),
                    settings: opened.opened.settings(),
                    observed: BTreeMap::new(),
                })))
            }
            OwnerEffect::ActivateRestored { run, .. } => {
                let opened = lock(&self.restores).remove(&run.attempt);
                let result = match opened {
                    Some(opened) => self
                        .attach_reader(address, run.generation, opened.opened, completions)
                        .map(|()| {
                            self.restored_skills =
                                opened.replay.skills.map(|offers| (run, offers.skills))
                        }),
                    None => Err(ActivationRefusal::OpeningNotHeld),
                };
                Ok(Some(OwnerEvent::Prepare(RestorePreparation::Activation {
                    run,
                    result,
                })))
            }
            OwnerEffect::Authorize {
                authorization,
                work,
            } => self.authorize(address, authorization, work, completions),
            OwnerEffect::DrainCancel(authorization) => {
                match self.work_binding.begin_cancel(
                    authorization.clone(),
                    &mut || completions.reserve_work_reply(address),
                    Box::pin(self.stop.clone().cancelled_owned()),
                ) {
                    CancelDrainStart::AlreadyDrained => Ok(Some(OwnerEvent::Dispatch(
                        DispatchResult::CancelDrainFinished(authorization),
                    ))),
                    CancelDrainStart::Waiting => Ok(None),
                    CancelDrainStart::Refused(CancelReservationRefusal::Stopped) => {
                        Err(OwnerTaskError::ExecutorStopped)
                    }
                }
            }
            OwnerEffect::TakeCancel {
                authorization,
                expired,
            } => {
                let wait = if expired {
                    CancelDrainWait::Expired
                } else {
                    CancelDrainWait::Drained
                };
                Ok(Some(OwnerEvent::Dispatch(
                    self.work_binding.send_cancel(authorization, wait),
                )))
            }
            OwnerEffect::Revoke { authorization, .. } => {
                Ok(Some(OwnerEvent::Dispatch(self.revoke_work(authorization))))
            }
            OwnerEffect::CallbackMembership(change) => {
                self.approvals
                    .apply_membership_for_test(&self.id, address.incarnation, change);
                self.wire.apply_membership(address.incarnation, change);
                if let TurnMembership::End { turn, .. }
                | TurnMembership::RemoveOnRevoke { turn, .. } = change
                    && self
                        .active_approval
                        .as_ref()
                        .is_some_and(|(held, _)| *held == turn)
                {
                    self.active_approval = None;
                    lock(&self.shared).active_context = None;
                }
                Ok(None)
            }
            OwnerEffect::RetireRoute(generation, _) => {
                if let Some(stop) = self.readers.remove(&generation) {
                    stop.cancel();
                }
                lock(&self.restores).retain(|_, opened| opened.generation != generation);
                Ok(None)
            }
            OwnerEffect::ReopenRoute(run) => {
                self.wire
                    .reopen_route(Self::transport_run(address, run.generation), run.attempt);
                Ok(None)
            }
            OwnerEffect::Publish(batch) => Ok(Some(self.publish(address, batch))),
            OwnerEffect::Reply(reply) | OwnerEffect::ReplyUnsaved(reply) => {
                let operation = match &reply {
                    SessionOwnerReply::RestoreFinished(result) => result.attempt.attempt.0,
                    SessionOwnerReply::CloseFinished { run, .. } => run.attempt.0,
                    SessionOwnerReply::SettingFinished { setting, .. }
                    | SessionOwnerReply::SettingKept { setting }
                    | SessionOwnerReply::SettingNotSent { setting, .. }
                    | SessionOwnerReply::ModelFastFinished { setting, .. } => {
                        setting.change.attempt.0
                    }
                    SessionOwnerReply::PromptCompleted { input, .. }
                    | SessionOwnerReply::PromptFailed { input, .. }
                    | SessionOwnerReply::PromptCancelUnconfirmed { input }
                    | SessionOwnerReply::SteerInvalidReply { input }
                    | SessionOwnerReply::InputFinished { input, .. }
                    | SessionOwnerReply::InputUnsent { input, .. }
                    | SessionOwnerReply::SteerStarted { input, .. } => {
                        if let Some(stored) = lock(&self.shared).inputs.remove(&input.input)
                            && let Some(notice) = stored.dispatch
                        {
                            let _gone =
                                notice.send(ProviderPromptDispatchObservation::NotSubmitted);
                        }
                        input.operation
                    }
                };
                if let Some(settle) = lock(&self.shared).replies.remove(&operation) {
                    let _gone = settle.send(reply);
                }
                Ok(None)
            }
            OwnerEffect::PromptTaken(input) => Ok(self.submit_item(input, true)),
            OwnerEffect::SteerSubmitted(input) => Ok(self.submit_item(input, false)),
            OwnerEffect::CancelSent { drain, .. } => {
                lock(&self.shared)
                    .cancel_report
                    .send_replace(Some(Ok(drain)));
                Ok(None)
            }
            OwnerEffect::CancelNotSent { reason, .. } => {
                lock(&self.shared)
                    .cancel_report
                    .send_replace(Some(Err(reason)));
                Ok(None)
            }
            OwnerEffect::ProviderStartedTurn(input) => Ok(self.submit_item(input, false)),
            OwnerEffect::Arm { .. }
            | OwnerEffect::CreateSettled { .. }
            | OwnerEffect::RestoreSettled { .. }
            | OwnerEffect::InputQueued(_)
            | OwnerEffect::SettingQueued { .. }
            | OwnerEffect::ForwardTool { .. } => Ok(None),
        }
    }
}
