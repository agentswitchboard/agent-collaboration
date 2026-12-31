//! Holds restore route readiness without suspending the real owner executor.

use provider_session_machines::{
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        EffectOutcome, OwnerAddress, OwnerEffect, OwnerEvent, PublicationBatch, PublicationResult,
        RestoreLoadReadback, RestorePreparation, RestoreResult, RestoredMode, RunAttempt,
        SessionOwnerReply, SessionStoreRequest, SessionStoreResult, SessionWireRequest,
        SessionWireResult, WireOutcome,
    },
};
use switchboard_harness_contracts::ReplayCompleteness;
use switchboard_harness_controller::session_owner_task::{
    OwnerCallerWakes, OwnerCompletionPort, OwnerTaskError, SessionOwnerPorts,
};
use tokio::sync::oneshot;

pub(super) struct RoutePreparationPorts {
    pub(super) route_preparing: Option<oneshot::Sender<RunAttempt<LoadAttempt>>>,
    pub(super) restore_finished: Option<oneshot::Sender<RestoreResult>>,
}

impl SessionOwnerPorts for RoutePreparationPorts {
    #[expect(
        clippy::panic,
        clippy::panic_in_result_fn,
        reason = "An unexpected restore effect violates the fixture contract. Only port failures return OwnerTaskError."
    )]
    fn execute(
        &mut self,
        _address: OwnerAddress,
        effect: OwnerEffect,
        _completions: &OwnerCompletionPort,
        _wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        Ok(match effect {
            OwnerEffect::Store(SessionStoreRequest::ReadRestoreSetup(run)) => {
                Some(OwnerEvent::Store(SessionStoreResult::RestoreSetup {
                    run,
                    outcome: EffectOutcome::Applied,
                }))
            }
            OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, .. }) => {
                Some(OwnerEvent::Store(SessionStoreResult::Terminal {
                    write,
                    outcome: EffectOutcome::Applied,
                }))
            }
            OwnerEffect::Wire(SessionWireRequest::Restore { run, .. }) => {
                Some(OwnerEvent::Wire(SessionWireResult::Restore {
                    run,
                    replay: Some(ReplayCompleteness::Complete),
                    outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                        model: None,
                        effort: None,
                        fast_fallback_application: None,
                        catalogue: Default::default(),
                        router_auto_requested: false,
                        mode: RestoredMode::Observed,
                        fast_on: None,
                    }),
                }))
            }
            OwnerEffect::PrepareHost { run, .. } => {
                Some(OwnerEvent::Prepare(RestorePreparation::HostReady {
                    run,
                    capabilities: Default::default(),
                    settings: Default::default(),
                    observed: Default::default(),
                }))
            }
            OwnerEffect::PrepareRoute(run) => {
                self.route_preparing
                    .take()
                    .ok_or(OwnerTaskError::ExecutorStopped)?
                    .send(run)
                    .map_err(|_| OwnerTaskError::ExecutorStopped)?;
                None
            }
            OwnerEffect::ActivateRestored { run, .. } => {
                Some(OwnerEvent::Prepare(RestorePreparation::Activation {
                    run,
                    result: Ok(()),
                }))
            }
            OwnerEffect::Publish(
                PublicationBatch::Commit { id, .. } | PublicationBatch::Rebase { id, .. },
            ) => Some(OwnerEvent::Publication(PublicationResult::Applied(id))),
            OwnerEffect::Reply(SessionOwnerReply::RestoreFinished(result)) => {
                self.restore_finished
                    .take()
                    .ok_or(OwnerTaskError::ExecutorStopped)?
                    .send(result)
                    .map_err(|_| OwnerTaskError::ExecutorStopped)?;
                None
            }
            OwnerEffect::Arm { .. } | OwnerEffect::RestoreSettled { .. } => None,
            unexpected => {
                panic!("unexpected restore effect in RoutePreparationPorts: {unexpected:?}")
            }
        })
    }
}
