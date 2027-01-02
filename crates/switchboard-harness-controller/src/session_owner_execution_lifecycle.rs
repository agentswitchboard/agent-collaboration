//! Open and activate a session through its owner binding.

use super::{ActiveTurnApproval, ApprovalLeaseMoment, OwnerRun, SessionOwnerExecution};
use crate::session_access_log::{AccessEnd, access_revoked};
use crate::session_owner_lifecycle_reports::LifecycleObservationScope;
use crate::session_owner_task::{OwnerCompletionPort, OwnerTaskError};
use provider_session_machines::{
    ProviderSettingsCatalog,
    harness_lifecycle::{
        AUTO_PERMISSION_MODE, AcceptedRunSettings, ActivationRefusal, ActivationSetup,
        ApprovalLeaseRefusalReason, CreateAttempt, ExactTurn, HarnessSessionId, LifecycleRefusal,
        LifecycleReply, OpenAttempt, OpenRequest, OpeningFact, OpeningFailure,
        RestoreSettingRefusal, RestoredOpening, RunRetirement, SessionCreatedSetupFact,
        SettingAttempt, TransportRun, owner_event_for_restore_setting,
        owner_event_for_unsent_restore_setting,
    },
    session_lifecycle_machine::{LoadAttempt, RestoreVia},
    session_owner::{
        OwnerAddress, OwnerEvent, OwnerSetting, PreparationStage, ReplyAdmission, RestoreFailure,
        RestorePreparation, RunAttempt, SessionWireResult, WireOutcome,
    },
    session_setting_machine::SettingValueId,
};
use std::{path::PathBuf, sync::Arc};
#[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
use switchboard_harness_shared_mechanics::work_observation::WorkObservationSink;
use tokio_util::sync::CancellationToken;

impl SessionOwnerExecution {
    pub(super) fn release_observed_approval(
        &mut self,
        generation: provider_session_machines::SessionGeneration,
    ) {
        if let Some(run) = self.routes.get_mut(&generation) {
            run.observed_approval.take();
        }
    }

    pub(super) fn install_observed_approval(
        &mut self,
        owner: OwnerAddress,
        generation: provider_session_machines::SessionGeneration,
        turn: provider_session_machines::session_turn_machine::TurnId,
    ) {
        let Some(run) = self.routes.get_mut(&generation) else {
            return;
        };
        if run.approval.is_some() || run.observed_approval.is_some() {
            return;
        }
        let (Some(approver), Some((binding_generation, retirement))) =
            (&self.session_approver, &self.approval_source)
        else {
            return;
        };
        let Ok(operation_id) = turn.0.to_string().try_into() else {
            return;
        };
        let context = crate::ExternalProviderApprovalContext {
            requester: approver.clone(),
            approver: approver.clone(),
            target: self.target.clone(),
            operation_id,
            binding_generation: binding_generation.clone(),
            binding_retirement: retirement.clone(),
            owner_scope: None,
        };
        let exact = ExactTurn {
            run: TransportRun {
                incarnation: owner.incarnation,
                generation,
            },
            turn,
        };
        match self
            .binding
            .install_approval_lease_for_observed_turn(exact, context)
        {
            Ok(lease) => run.observed_approval = Some(lease),
            Err(reason) if reason.0 == ApprovalLeaseRefusalReason::ContextUnavailable => {}
            Err(reason) => tracing::warn!(?reason, "observed approval lease refused"),
        }
    }

    pub(crate) fn bind_created_token(
        &mut self,
        pending: crate::session_mcp_token_port::PendingCreateTokenGuard,
        generation: u64,
    ) {
        if let Some(leases) = pending(self.target.clone(), generation) {
            self.mcp_token_custody = Some(leases);
        }
    }

    pub(super) fn revoke_generation(&mut self, generation: u64, cause: AccessEnd) {
        if let Some(leases) = &mut self.mcp_token_custody {
            access_revoked(
                &self.target.session_id,
                cause,
                leases.revoke_generation(generation),
                &self.shutdown,
            );
        }
    }

    pub(crate) fn with_mcp_tokens(
        mut self,
        tokens: Option<crate::session_mcp_token_port::TokenCustody>,
        shutdown: CancellationToken,
    ) -> Self {
        self.shutdown = shutdown;
        self.mcp_token_custody = tokens.map(|tokens| tokens.for_session(self.target.clone()));
        self
    }

    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    pub(crate) fn with_work_observer(
        mut self,
        observer: Option<Arc<dyn WorkObservationSink>>,
    ) -> Self {
        self.work_observer = observer;
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_preparation_fixture(
        mut self,
        fixture: Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
    ) -> Self {
        self.preparation_fixture = fixture;
        self
    }

    pub(super) fn restore(
        &mut self,
        owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
        via: RestoreVia,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let Some(saved) = self.storage.take_setup(run.attempt) else {
            return Ok(Some(restore_failed(
                run,
                RestoreFailure::LocalPrerequisite {
                    stage: PreparationStage::SavedSetup,
                },
            )));
        };
        let cwd = self
            .storage
            .explicit_working_directory(run.attempt)
            .unwrap_or_else(|| PathBuf::from(String::from(saved.working_directory.clone())));
        let mut setup = crate::provider_session_setup::restore_setup(
            &self.work_roots,
            cwd,
            saved.requested_policy.access,
            &saved.resume,
        );
        let lease_revoker = match self
            .mcp_token_custody
            .as_mut()
            .map_or(Ok(None), |leases| leases.restore(run.generation.number()))
        {
            Ok(Some((credential, revoker))) => {
                setup.mcp_session_auth = Some(credential);
                let session = self.target.session_id.clone();
                let shutdown = self.shutdown.clone();
                Some(move |cause| access_revoked(&session, cause, revoker(), &shutdown))
            }
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, "failed to mint per-session Hop 1 MCP token for restore");
                return Ok(Some(restore_failed(
                    run,
                    RestoreFailure::LocalPrerequisite {
                        stage: PreparationStage::HostSetup,
                    },
                )));
            }
        };
        let completion = completions
            .reserve(owner)?
            .map_if(move |fact| restore_reply(run, via, fact, lease_revoker));
        let recreate_if_empty =
            saved.resume.empty_unprompted && saved.resume.provider_resume_session_id.is_none();
        let restore_session = saved
            .resume
            .provider_resume_session_id
            .map(String::from)
            .unwrap_or_else(|| self.session_id());
        self.session_approver = Some(saved.approver.clone());
        let requested_mode = saved.resume.requested_mode;
        let router_auto_requested = requested_mode.as_deref() == Some(AUTO_PERMISSION_MODE);
        let cancel = CancellationToken::new();
        let events = self
            .observations
            .observed_at(LifecycleObservationScope::Restoring(run), cancel.clone());
        if self
            .binding
            .open(
                OpenRequest::Restore {
                    owner,
                    run,
                    session: HarnessSessionId(restore_session),
                    via,
                    setup,
                    requested_mode,
                    requested_model: saved.resume.requested_model,
                    requested_effort: saved.resume.requested_effort,
                    recreate_if_empty,
                },
                completion,
                events,
                Box::pin(cancel.clone().cancelled_owned()),
            )
            .is_err()
        {
            self.revoke_generation(run.generation.number(), AccessEnd::RestoreFailed);
            return Ok(Some(restore_failed(run, RestoreFailure::NotEnqueued)));
        }
        self.routes.insert(
            run.generation,
            OwnerRun {
                cancel,
                router_auto_requested,
                approval: None,
                observed_approval: None,
            },
        );
        Ok(None)
    }

    pub(super) fn restore_setting(
        &self,
        address: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        value: SettingValueId,
        catalogue: &ProviderSettingsCatalog,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let attempt = SettingAttempt {
            restore: run,
            setting,
            value,
            catalogue: catalogue.clone().into_record(),
        };
        match self
            .binding
            .put_setting_back(attempt, &mut || match completions.reserve(address) {
                Ok(completion) => {
                    ReplyAdmission::Reserved(completion.map(owner_event_for_restore_setting))
                }
                Err(OwnerTaskError::ExecutorStopped) => ReplyAdmission::OwnerStopped,
            }) {
            Ok(()) => Ok(None),
            Err(RestoreSettingRefusal::Harness(_)) => {
                Ok(Some(owner_event_for_unsent_restore_setting(run, setting)))
            }
            Err(RestoreSettingRefusal::ReplyReservation) => Err(OwnerTaskError::ExecutorStopped),
        }
    }

    pub(crate) fn activate(
        &mut self,
        setup: ActivationSetup,
        accepted: AcceptedRunSettings,
    ) -> Result<(), ActivationRefusal> {
        let (generation, cancel) = match setup {
            ActivationSetup::Created { generation, .. } => (generation, CancellationToken::new()),
            ActivationSetup::Restored(run) => (
                run.generation,
                self.routes
                    .get(&run.generation)
                    .ok_or(ActivationRefusal::OpeningNotHeld)?
                    .cancel
                    .clone(),
            ),
        };
        let router_auto_requested = accepted.router_auto_requested;
        let events = self.observations.observed_at(
            LifecycleObservationScope::Activated(generation),
            cancel.clone(),
        );
        self.binding.activate(
            setup,
            accepted,
            events,
            Box::pin(cancel.clone().cancelled_owned()),
        )?;
        if matches!(setup, ActivationSetup::Created { .. }) {
            self.routes.insert(
                generation,
                OwnerRun {
                    cancel,
                    router_auto_requested,
                    approval: None,
                    observed_approval: None,
                },
            );
        }
        Ok(())
    }

    pub(crate) fn save_creation_selection(
        &self,
        address: OwnerAddress,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<
        crate::session_store_lane::SessionStoreTicket,
        crate::session_store_lane::SessionStoreOfferError,
    > {
        self.storage.save_creation_selection(address, model, effort)
    }

    pub(crate) fn configure_created(
        &self,
        attempt: CreateAttempt,
        reply: LifecycleReply<SessionCreatedSetupFact>,
        retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        self.binding.configure_created(attempt, reply, retired)
    }

    pub(super) fn prepare_harness_settings(
        &self,
        owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
        catalogue: Arc<ProviderSettingsCatalog>,
        restore_notices: &[String],
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = (owner, completions);
        let accepted = AcceptedRunSettings {
            catalogue: catalogue.as_ref().clone().into_record(),
            router_auto_requested: self
                .routes
                .get(&run.generation)
                .is_some_and(|route| route.router_auto_requested),
        };
        if !restore_notices.is_empty() {
            tracing::warn!(
                ?run,
                count = restore_notices.len(),
                "saved settings were not fully restored"
            );
        }
        let preparation = match self.binding.accept_settings(
            OpenAttempt::Restore(run),
            &accepted,
            restore_notices,
        ) {
            Ok(report) => RestorePreparation::HostReady {
                run,
                capabilities: report.capabilities,
                settings: report.settings,
                observed: report.observed,
            },
            Err(_) => RestorePreparation::Failed {
                run,
                stage: PreparationStage::HostSetup,
            },
        };
        #[cfg(any(test, feature = "test-support"))]
        {
            let failed = move || RestorePreparation::Failed {
                run,
                stage: PreparationStage::HostSetup,
            };
            let fixture = self.preparation_fixture.clone();
            if let Some(release) = fixture.hold_restore() {
                let completion = completions.reserve(owner)?;
                self.tasks.spawn(async move {
                    let _released = release.await;
                    let result = if fixture.take_restore_fault() {
                        failed()
                    } else {
                        preparation
                    };
                    completion.send(OwnerEvent::Prepare(result));
                    #[cfg(any(test, feature = "test-support"))]
                    fixture.witness_restore_completion_queued();
                });
                return Ok(None);
            }
            if fixture.take_restore_fault() {
                return Ok(Some(OwnerEvent::Prepare(failed())));
            }
        }
        Ok(Some(OwnerEvent::Prepare(preparation)))
    }

    pub(super) fn install_approval_for(
        &self,
        owner: OwnerAddress,
        input: &provider_session_machines::session_owner::OwnerInput,
        moment: ApprovalLeaseMoment,
    ) -> Result<Option<ActiveTurnApproval>, ApprovalLeaseRefusalReason> {
        let Some(context) = self.calls.take_approval(&input.input) else {
            return Ok(None);
        };
        let approver = context.approver.clone();
        let turn = ExactTurn {
            run: TransportRun {
                incarnation: owner.incarnation,
                generation: input.generation,
            },
            turn: input.turn,
        };
        let lease = match moment {
            ApprovalLeaseMoment::BeforeOffer => self
                .binding
                .install_approval_lease_before_offer(turn, context)
                .map_err(|refusal| refusal.0),
            ApprovalLeaseMoment::ObservedTurn => self
                .binding
                .install_approval_lease_for_observed_turn(turn, context)
                .map_err(|refusal| refusal.0),
        }?;
        Ok(Some(ActiveTurnApproval {
            turn: input.turn,
            approver,
            _lease: lease,
        }))
    }
}

impl Drop for SessionOwnerExecution {
    fn drop(&mut self) {
        self.storage.stop_dispatch_waits();
        for route in self.routes.values() {
            route.cancel.cancel();
        }
        if let Some(leases) = &mut self.mcp_token_custody {
            access_revoked(
                &self.target.session_id,
                AccessEnd::TaskEnded,
                leases.revoke_remaining(),
                &self.shutdown,
            );
        }
    }
}

pub(super) fn lifecycle_settings(
    settings: &provider_session_machines::session_owner::AcceptedRunSettings,
) -> AcceptedRunSettings {
    AcceptedRunSettings {
        catalogue: settings.catalogue.as_ref().clone().into_record(),
        router_auto_requested: settings.router_auto_requested,
    }
}

fn restore_reply(
    expected: RunAttempt<LoadAttempt>,
    via: RestoreVia,
    fact: OpeningFact,
    lease_revoker: Option<impl FnOnce(AccessEnd)>,
) -> Option<OwnerEvent> {
    match fact {
        OpeningFact::Restored { run, opening } if expected == run => {
            let (readback, replay) = match (via, opening) {
                (
                    RestoreVia::Load,
                    RestoredOpening::Loaded {
                        readback, replay, ..
                    },
                ) => (readback, Some(replay)),
                (RestoreVia::Resume, RestoredOpening::Resumed { readback, .. }) => (readback, None),
                _ => {
                    if let Some(revoker) = lease_revoker {
                        revoker(AccessEnd::RestoreFailed);
                    }
                    return None;
                }
            };
            Some(OwnerEvent::Wire(SessionWireResult::Restore {
                run,
                replay,
                outcome: WireOutcome::Confirmed(
                    provider_session_machines::session_owner::RestoreLoadReadback {
                        catalogue: Arc::new(ProviderSettingsCatalog::from_record(
                            readback.catalogue,
                        )),
                        router_auto_requested: readback.router_auto_requested,
                        model: readback.model,
                        effort: readback.effort,
                        fast_fallback_application: readback.fast_fallback_application,
                        mode: readback.mode,
                        fast_on: readback.fast_on,
                    },
                ),
            }))
        }
        OpeningFact::RestoreFailed { run, failure } if expected == run => {
            if let Some(revoker) = lease_revoker {
                revoker(if matches!(failure, OpeningFailure::Disconnected) {
                    AccessEnd::ConnectionLost
                } else {
                    AccessEnd::RestoreFailed
                });
            }
            Some(restore_failed(
                run,
                match failure {
                    OpeningFailure::Lost { reported } => RestoreFailure::Lost { reported },
                    OpeningFailure::Refused(failure) => RestoreFailure::Refused(failure),
                    OpeningFailure::ProviderError(failure) => {
                        RestoreFailure::ProviderError(failure)
                    }
                    OpeningFailure::NoAnswer => RestoreFailure::NoAnswer,
                    OpeningFailure::Closed => RestoreFailure::Closed,
                    OpeningFailure::ReplayNotKnown => RestoreFailure::LocalPrerequisite {
                        stage: PreparationStage::Route,
                    },
                    OpeningFailure::Disconnected => RestoreFailure::Disconnected,
                    OpeningFailure::OutcomeUnknown => RestoreFailure::OutcomeUnknown,
                    OpeningFailure::Unavailable { diagnostic } => {
                        tracing::warn!(%diagnostic,"could not prepare the local restore route");
                        RestoreFailure::LocalPrerequisite {
                            stage: PreparationStage::Route,
                        }
                    }
                },
            ))
        }
        _ => None,
    }
}

fn restore_failed(run: RunAttempt<LoadAttempt>, failure: RestoreFailure) -> OwnerEvent {
    OwnerEvent::Wire(SessionWireResult::RestoreFailed { run, failure })
}
