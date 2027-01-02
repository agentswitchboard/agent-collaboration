//! Execute the effects of one adopted session owner.

use crate::session_access_log::AccessEnd;
#[cfg(any(test, feature = "test-support"))]
use crate::session_owner_preparation_fixture::ControllerPanic;
use crate::session_owner_task::{
    OwnerCallerWakes, OwnerCompletionPort, OwnerTaskError, SessionOwnerPorts,
};
use crate::{
    session_owner_calls::{InputAcceptance, SessionOwnerCalls},
    session_owner_lifecycle_reports::{SessionHarnessBinding, SessionOwnerLifecycleReports},
    session_owner_publication::SessionOwnerPublisher,
    session_owner_storage::SessionOwnerStorage,
};
use collaboration_protocol::{ProviderIdentity, SessionRef};
use lifecycle::lifecycle_settings;
use provider_session_machines::{
    SessionGeneration,
    harness_lifecycle::{ActivationSetup, ApprovalLease, Held, OpenAttempt, owner_event_for_close},
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        AuthorizedWork, CancelDrainStart, CancelDrainWait, CancelReservationRefusal,
        DispatchAuthorization, DispatchResult, OwnerAddress, OwnerEffect, OwnerEvent, OwnerInput,
        PreparationStage, PublicationBatch, PublicationFact, RefusedWorkMove, ReplyAdmission,
        ReservedWorkReply, RestorePreparation, RunAttempt, SessionOwnerReply, SessionStoreRequest,
        SessionWireRequest, SessionWireResult, SettingOffer, SteerIdlePolicy, SteerOrigin,
        TakeBackRefusal, TurnDispatchMark, TurnMembership, WorkOfferRefusal,
    },
    session_setting_machine::SettingValueId,
};
use std::{collections::BTreeMap, sync::Arc};
#[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
use switchboard_harness_shared_mechanics::work_observation::{
    WorkObservationKind, WorkObservationSink,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[path = "session_owner_execution_lifecycle.rs"]
mod lifecycle;
mod work_offer;

pub struct SessionOwnerExecution {
    target: SessionRef,
    pub(crate) session_approver: Option<ProviderIdentity>,
    pub(crate) approval_source:
        Option<(collaboration_protocol::CodexGeneration, CancellationToken)>,
    binding: SessionHarnessBinding,
    observations: Arc<SessionOwnerLifecycleReports>,
    storage: SessionOwnerStorage,
    publisher: SessionOwnerPublisher,
    calls: Arc<SessionOwnerCalls>,
    tasks: TaskTracker,
    routes: BTreeMap<SessionGeneration, OwnerRun>,
    work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    shutdown: CancellationToken,
    mcp_token_custody: Option<Box<dyn crate::session_mcp_token_port::GenerationTokenLeaseGuard>>,
    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    work_observer: Option<Arc<dyn WorkObservationSink>>,
    #[cfg(any(test, feature = "test-support"))]
    preparation_fixture: Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
}

struct OwnerRun {
    cancel: CancellationToken,
    router_auto_requested: bool,
    approval: Option<ActiveTurnApproval>,
    observed_approval: Option<Box<dyn ApprovalLease>>,
}

struct ActiveTurnApproval {
    turn: provider_session_machines::session_turn_machine::TurnId,
    approver: ProviderIdentity,
    _lease: Box<dyn ApprovalLease>,
}

enum ApprovalLeaseMoment {
    BeforeOffer,
    ObservedTurn,
}

impl SessionOwnerExecution {
    pub fn new(
        target: SessionRef,
        binding: SessionHarnessBinding,
        observations: Arc<SessionOwnerLifecycleReports>,
        storage: SessionOwnerStorage,
        publisher: SessionOwnerPublisher,
        calls: Arc<SessionOwnerCalls>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) -> Self {
        let tasks = storage.task_tracker();
        Self {
            target,
            session_approver: None,
            approval_source: None,
            binding,
            observations,
            storage,
            publisher,
            calls,
            tasks,
            work_roots,
            shutdown: CancellationToken::new(),
            mcp_token_custody: None,
            routes: BTreeMap::new(),
            #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
            work_observer: None,
            #[cfg(any(test, feature = "test-support"))]
            preparation_fixture: Arc::default(),
        }
    }

    fn session_id(&self) -> String {
        String::from(self.target.session_id.clone())
    }

    fn submitted_input(&self, input: OwnerInput) -> Option<OwnerEvent> {
        let content = self.calls.content(&input.input)?;
        let text = content.submitted_text()?.to_owned();
        Some(OwnerEvent::SubmittedInput {
            input,
            item: session_event_model::SessionItem {
                item_id: uuid::Uuid::now_v7().to_string(),
                kind: session_event_model::SessionItemKind::UserMessage,
                text: Some(text),
            },
        })
    }
}

impl SessionOwnerPorts for SessionOwnerExecution {
    fn silent_restore_message(
        &self,
        _owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
    ) -> Option<&'static str> {
        self.binding.silent_restore_message(run)
    }

    fn execute_dispatch_mark(
        &mut self,
        owner: OwnerAddress,
        mark: TurnDispatchMark,
        deadline: router_clock::ClockInstant,
        completions: &OwnerCompletionPort,
        _caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        #[cfg(any(test, feature = "test-support"))]
        self.preparation_fixture.hold_dispatch_mark(deadline);
        self.storage
            .execute_dispatch_mark(owner, mark.input, deadline, completions)
    }

    fn execute(
        &mut self,
        owner: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        #[cfg(any(test, feature = "test-support"))]
        self.preparation_fixture.before_effect(&effect);
        let saved = matches!(effect, OwnerEffect::Reply(_));
        match effect {
            OwnerEffect::InstallObservedTurnApprovalLease { generation, turn } => {
                self.install_observed_approval(owner, generation, turn);
                Ok(None)
            }
            OwnerEffect::ReleaseObservedTurnApprovalLease { generation } => {
                self.release_observed_approval(generation);
                Ok(None)
            }
            OwnerEffect::RecordProviderSessionReset {
                run,
                new_provider_session_id,
            } => {
                let id =
                    collaboration_protocol::SessionId::try_from(new_provider_session_id.0.clone())
                        .map_err(|_| OwnerTaskError::ExecutorStopped)?;
                self.binding
                    .note_provider_session_reset(run, new_provider_session_id);
                self.storage.save_provider_resume_session_id(owner, id)?;
                Ok(None)
            }
            OwnerEffect::RecordDeliveryEvidence(placement) => {
                self.calls.offer_delivery_evidence(
                    placement,
                    completions.reserve(owner)?,
                    &self.tasks,
                );
                Ok(None)
            }
            OwnerEffect::Store(request) => {
                #[cfg(any(test, feature = "test-support"))]
                self.preparation_fixture.before_store_offer(&request);
                // A queued prompt is not marked while it could not be sent (D41).
                if let SessionStoreRequest::MarkQueuedDispatch(input) = &request
                    && let Some(wait) = self.publisher.recording_wait()
                {
                    return self
                        .storage
                        .park_for_recording(
                            owner,
                            input.clone(),
                            wait,
                            self.publisher.until_recording_current(),
                            completions,
                        )
                        .map(Some);
                }
                self.storage.execute(owner, request, completions)
            }
            OwnerEffect::Wire(SessionWireRequest::Restore { run, via }) => {
                self.restore(owner, run, via, completions)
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
            }) => self.restore_setting(owner, run, setting, value, &catalogue, completions),
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff {
                run,
                setting,
                catalogue,
            }) => self.restore_setting(
                owner,
                run,
                setting,
                SettingValueId("off".into()),
                &catalogue,
                completions,
            ),
            OwnerEffect::Wire(SessionWireRequest::Close(run)) => {
                let completion = completions.reserve(owner)?.map(owner_event_for_close);
                let unavailable = self.binding.close(run, completion).is_err();
                Ok(unavailable.then_some(OwnerEvent::Wire(SessionWireResult::CloseNotSent(run))))
            }
            OwnerEffect::Wire(SessionWireRequest::Create { .. })
            | OwnerEffect::ActivateCreated { .. } => Err(OwnerTaskError::ExecutorStopped),
            OwnerEffect::ActivateRestored { run, accepted } => {
                let result = self.activate(
                    ActivationSetup::Restored(run),
                    lifecycle_settings(&accepted),
                );
                if let Err(reason) = result {
                    tracing::debug!(?run, ?reason, "session harness refused activation");
                    self.revoke_generation(run.generation.number(), AccessEnd::ActivationRefused);
                }
                Ok(Some(OwnerEvent::Prepare(RestorePreparation::Activation {
                    run,
                    result,
                })))
            }
            OwnerEffect::PrepareRoute(run) => Ok(Some(OwnerEvent::Prepare(
                if self.binding.opening_is_held(OpenAttempt::Restore(run)) == Held::Held {
                    RestorePreparation::RouteReady(run)
                } else {
                    self.revoke_generation(run.generation.number(), AccessEnd::ActivationRefused);
                    RestorePreparation::Failed {
                        run,
                        stage: PreparationStage::Route,
                    }
                },
            ))),
            OwnerEffect::PrepareHost {
                run,
                catalogue,
                restore_notices,
            } => {
                self.prepare_harness_settings(owner, run, catalogue, &restore_notices, completions)
            }
            OwnerEffect::Authorize {
                authorization,
                work,
            } => self.authorize(owner, authorization, work, completions),
            OwnerEffect::DrainCancel(authorization) => {
                let stop = self
                    .routes
                    .get(&authorization.run)
                    .map(|route| route.cancel.clone())
                    .unwrap_or_default();
                match self.binding.begin_cancel(
                    authorization.clone(),
                    &mut || completions.reserve_work_reply(owner),
                    Box::pin(stop.cancelled_owned()),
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
                let result = self.binding.send_cancel(authorization, wait);
                Ok(Some(OwnerEvent::Dispatch(result)))
            }
            OwnerEffect::Revoke { authorization, .. } => Ok(Some(OwnerEvent::Dispatch(
                take_back_work(authorization, |authorization| {
                    self.binding.take_back(authorization)
                }),
            ))),
            OwnerEffect::CallbackMembership(change) => {
                self.binding.set_scope(change);
                if let TurnMembership::End { turn, .. } = change {
                    self.calls.end_turn(turn);
                }
                if let TurnMembership::End { run, turn }
                | TurnMembership::RemoveOnRevoke { run, turn } = change
                    && let Some(runtime) = self.routes.get_mut(&run)
                    && runtime
                        .approval
                        .as_ref()
                        .is_some_and(|active| active.turn == turn)
                {
                    runtime.approval = None;
                }
                Ok(None)
            }
            OwnerEffect::Publish(batch) => {
                if let PublicationBatch::Commit { facts, .. } = &batch {
                    for fact in facts {
                        if let PublicationFact::Settings {
                            run,
                            accepted: Some(accepted),
                            ..
                        } = fact
                        {
                            self.binding
                                .use_settings(*run, lifecycle_settings(accepted));
                        }
                    }
                }
                #[cfg(any(test, feature = "test-support"))]
                let ends_turn =
                    crate::session_owner_preparation_fixture::publishes_turn_ending(&batch);
                let published = self.publisher.publish(owner, batch, completions)?;
                #[cfg(any(test, feature = "test-support"))]
                if ends_turn {
                    self.preparation_fixture.hold_terminal_publication();
                }
                Ok(published)
            }
            OwnerEffect::Reply(reply) | OwnerEffect::ReplyUnsaved(reply) => {
                self.storage.release_dispatch_wait(&reply);
                if saved
                    && let SessionOwnerReply::SettingFinished { setting, .. }
                    | SessionOwnerReply::SettingNotSent { setting, .. }
                    | SessionOwnerReply::ModelFastFinished { setting, .. } = &reply
                {
                    self.storage.forget_setting(*setting);
                }
                self.calls.settle(reply, saved, Some(caller_wakes));
                #[cfg(any(test, feature = "test-support"))]
                self.preparation_fixture.panic_at(ControllerPanic::Reply);
                Ok(None)
            }
            OwnerEffect::RestoreSettled { operation, result } => {
                self.calls.deliver_restore(operation, result, caller_wakes);
                #[cfg(any(test, feature = "test-support"))]
                self.preparation_fixture
                    .panic_at(ControllerPanic::Dependent);
                Ok(None)
            }
            OwnerEffect::RetireRoute(run, cause) => {
                if let Some(route) = self.routes.remove(&run) {
                    route.cancel.cancel();
                }
                self.revoke_generation(run.number(), cause.into());
                self.binding.retire(run);
                Ok(None)
            }
            OwnerEffect::ReopenRoute(run) => {
                self.binding.admit_again(run);
                Ok(None)
            }
            OwnerEffect::InputQueued(input) => {
                self.calls
                    .accepted(input.operation, InputAcceptance::Queued, Some(caller_wakes));
                Ok(None)
            }
            OwnerEffect::SettingQueued { .. } => {
                #[cfg(any(test, feature = "test-support"))]
                self.storage.notice_queued_setting();
                Ok(None)
            }
            OwnerEffect::PromptTaken(input) => {
                self.calls.prompt_taken(input.clone(), caller_wakes);
                Ok(self.submitted_input(input))
            }
            OwnerEffect::SteerSubmitted(input) => Ok(self.submitted_input(input)),
            OwnerEffect::CancelSent {
                authorization,
                operation,
                drain,
            } => {
                use provider_session_machines::session_owner::CancelDrainReport;
                if let CancelDrainReport::Expired { pending } = &drain {
                    tracing::warn!(
                        session = %self.session_id(),
                        %authorization.authorization_seq,
                        ?pending,
                        "{}", CancelDrainReport::EXPIRED_SUMMARY
                    );
                }
                self.calls
                    .settle_cancel(&authorization, operation, Ok(drain), caller_wakes);
                Ok(None)
            }
            OwnerEffect::CancelNotSent {
                authorization,
                operation,
                reason,
            } => {
                self.calls
                    .settle_cancel(&authorization, operation, Err(reason), caller_wakes);
                Ok(None)
            }
            OwnerEffect::ProviderStartedTurn(input) => {
                self.release_observed_approval(input.generation);
                self.calls.record_active_turn(&input);
                if let Some(approval) = self
                    .install_approval_for(owner, &input, ApprovalLeaseMoment::ObservedTurn)
                    .ok()
                    .flatten()
                    && let Some(run) = self.routes.get_mut(&input.generation)
                {
                    run.approval = Some(approval);
                }
                tracing::debug!(turn = %input.turn.0, "started by a steer; its end isn't reported by the harness until it finishes");
                Ok(self.submitted_input(input))
            }
            OwnerEffect::Arm { .. }
            | OwnerEffect::AdoptProviderId { .. }
            | OwnerEffect::CreateSettled { .. }
            | OwnerEffect::ForwardTool { .. } => Ok(None),
        }
    }
}

fn reserve_work_reply(
    completions: &OwnerCompletionPort,
    owner: OwnerAddress,
) -> Result<ReservedWorkReply, OwnerTaskError> {
    match completions.reserve_work_reply(owner) {
        ReplyAdmission::Reserved(reply) => Ok(reply),
        ReplyAdmission::OwnerStopped => Err(OwnerTaskError::ExecutorStopped),
    }
}

fn definitely_unsent(authorization: DispatchAuthorization) -> OwnerEvent {
    OwnerEvent::Dispatch(DispatchResult::DefinitelyUnsent(authorization))
}

#[cfg(any(test, feature = "test-support"))]
pub use refusal::settle_refused_offer;
#[cfg(not(any(test, feature = "test-support")))]
use refusal::settle_refused_offer;
#[path = "session_owner_work_refusal.rs"]
mod refusal;

fn take_back_work(
    authorization: DispatchAuthorization,
    take_back: impl FnOnce(&DispatchAuthorization) -> Result<DispatchResult, TakeBackRefusal>,
) -> DispatchResult {
    take_back(&authorization).unwrap_or(DispatchResult::Revoked(authorization))
}
