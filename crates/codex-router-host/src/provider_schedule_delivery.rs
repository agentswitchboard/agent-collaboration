#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Adapts Host provider operations to the runtime's scheduled prompt runner.

use std::sync::Arc;

use collaboration_contracts::{LoadPolicy, SessionEventHub};
use collaboration_protocol::{ProviderOperationEffect, SessionId, SessionRef};
use collaboration_runtime::scheduled_prompt_runner::{
    ScheduledLoad, ScheduledPrompt, ScheduledPromptOutcomes, ScheduledPromptRunner,
    ScheduledSessionBackend, ScheduledSessionReadFailed, ScheduledSubmission,
};
use collaboration_runtime::{CompositeScheduledPromptRunner, ScheduledPromptTier};
use futures_util::future::BoxFuture;
use provider_session_machines::session_owner::{RevokeReason, SessionSnapshot};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunOutcome, StartScheduleRun};
use switchboard_message_system::schedule_run_port::{
    ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter,
};
use switchboard_session_store_contracts::{ManagedEndpoint, SessionDesiredState};

use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck, ProviderPromptContentsRequest,
    external_provider_supervisor::PromptBusyPolicy,
    provider_acp_session_loading::{
        ProviderSessionLoadOutcome, ProviderSessionLoadRejection, ensure_provider_session_loaded,
        saved_session_desired_state,
    },
    session_owner_calls::InputAcceptance,
    session_owner_notice::{NoticePlacement, NoticeRun},
};

pub(crate) fn managed_schedule_runner(
    supervisor: Arc<ExternalProviderSupervisor>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    hub: Arc<dyn SessionEventHub>,
    store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
) -> ScheduledPromptRunner {
    let clock = supervisor.clock();
    ScheduledPromptRunner::new(
        Arc::new(ProviderBackend {
            store,
            supervisor,
            ownership,
        }),
        hub,
        clock,
    )
}

pub(crate) fn schedule_execution_port(
    managed: Option<ScheduledPromptRunner>,
    native: impl ScheduledPromptTier + 'static,
) -> Arc<dyn ScheduleRunExecutionPort> {
    let mut tiers: Vec<Box<dyn ScheduledPromptTier>> = Vec::new();
    if let Some(runner) = managed {
        tiers.push(Box::new(runner));
    }
    tiers.push(Box::new(native));
    Arc::new(CompositeScheduleAdapter(
        CompositeScheduledPromptRunner::new(tiers),
    ))
}

struct CompositeScheduleAdapter(CompositeScheduledPromptRunner);

impl ScheduleRunExecutionPort for CompositeScheduleAdapter {
    fn recover_accepted_run<'a>(
        &'a self,
        attempt: switchboard_message_system::schedule_run_port::AcceptedAttemptRecovery,
        reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        Box::pin(async move {
            if let (Some(ManagedEndpoint::CodexLocal), Some(session), Some(turn)) = (
                attempt
                    .endpoint_id
                    .as_deref()
                    .and_then(ManagedEndpoint::parse),
                attempt.session_id.as_deref(),
                attempt.turn_id.as_deref(),
            ) {
                self.0
                    .recover_codex(
                        session,
                        turn,
                        attempt.deadline_at_ms,
                        &LinkReporter(reporter),
                    )
                    .await;
            } else if let Ok(summary) = "Router restarted while the scheduled turn was running"
                .to_owned()
                .try_into()
            {
                reporter.report(ScheduleRunOutcome::failed(summary)).await;
            }
        })
    }
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            if start.fresh_launch.is_some() {
                reporter.report(ScheduleRunOutcome::StartFailed{reason:switchboard_coordination_ports::schedule_tools::StartFailureReason::InternalFault}).await;
                return;
            }
            self.0
                .execute(
                    start.session_id.as_str(),
                    start.frozen_instruction.as_str(),
                    &LinkReporter(reporter),
                )
                .await;
        })
    }
}

struct LinkReporter<'run>(&'run dyn ScheduleRunReporter);

impl ScheduledPromptOutcomes for LinkReporter<'_> {
    fn captures_summary(&self) -> bool {
        self.0.captures_summary()
    }
    fn observe_target(&self, endpoint: String, turn: Option<String>) {
        self.0.observe_target(endpoint, turn);
    }
    fn mark_submission_started(&self) {
        self.0.mark_submission_started();
    }

    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        self.0.report(outcome)
    }
}

struct ProviderBackend {
    store: Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    supervisor: Arc<ExternalProviderSupervisor>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
}

impl ScheduledSessionBackend for ProviderBackend {
    fn saved_state<'call>(
        &'call self,
        session_id: &'call str,
    ) -> BoxFuture<'call, Result<Option<SessionDesiredState>, ScheduledSessionReadFailed>> {
        Box::pin(async move {
            saved_session_desired_state(&self.supervisor, &self.store, session_id)
                .await
                .map_err(|_| ScheduledSessionReadFailed)
        })
    }

    fn candidates(&self, session: &SessionId) -> Vec<SessionRef> {
        self.supervisor.schedule_targets(session.clone()).collect()
    }

    fn snapshot(&self, target: &SessionRef) -> Option<SessionSnapshot> {
        self.supervisor.owner_session_snapshot(target)
    }

    fn recorded<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> BoxFuture<'call, Result<bool, ScheduledSessionReadFailed>> {
        Box::pin(async move {
            self.supervisor
                .schedule_store()
                .lock()
                .await
                .session_record(target)
                .await
                .map(|record| record.is_some())
                .map_err(|_| ScheduledSessionReadFailed)
        })
    }

    fn load<'call>(&'call self, target: &'call SessionRef) -> BoxFuture<'call, ScheduledLoad> {
        Box::pin(async move {
            let outcome = ensure_provider_session_loaded(
                &self.supervisor,
                &self.store,
                self.ownership.as_ref(),
                target,
                LoadPolicy::MayLoad,
            )
            .await;
            match outcome {
                ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded => {
                    ScheduledLoad::Ready
                }
                ProviderSessionLoadOutcome::MissingRecord => ScheduledLoad::Missing,
                ProviderSessionLoadOutcome::UnsupportedLoad => ScheduledLoad::Unsupported,
                ProviderSessionLoadOutcome::Rejected {
                    reason: ProviderSessionLoadRejection::SessionNotFound { .. },
                    ..
                } => ScheduledLoad::SessionNotFound,
                ProviderSessionLoadOutcome::ClosedWhileLoading { .. } => ScheduledLoad::Blocked,
                ProviderSessionLoadOutcome::LiveElsewhere => ScheduledLoad::Busy,
                ProviderSessionLoadOutcome::Unavailable { .. }
                | ProviderSessionLoadOutcome::NotLoaded
                | ProviderSessionLoadOutcome::Rejected {
                    reason: ProviderSessionLoadRejection::ProviderRejected { .. },
                    ..
                } => ScheduledLoad::InternalFault,
            }
        })
    }

    fn submit<'call>(
        &'call self,
        target: &'call SessionRef,
        prompt: ScheduledPrompt,
        on_handoff: &'call (dyn Fn() + Send + Sync),
    ) -> BoxFuture<'call, ScheduledSubmission> {
        Box::pin(async move {
            let Ok(Some(record)) = self
                .supervisor
                .schedule_store()
                .lock()
                .await
                .session_record(target)
                .await
            else {
                return ScheduledSubmission::Failed(ProviderOperationEffect::None);
            };
            let request = ProviderPromptContentsRequest {
                operation_id: prompt.operation_id,
                input_id: prompt.input_id,
                target: target.clone(),
                requested_by: record.created_by,
                approver: record.approver,
                input: acp_client_runtime::ProviderTurnInput::Prompt(prompt.submission),
                busy: PromptBusyPolicy::RefuseBusy,
            };
            let run = NoticeRun {
                owner: prompt.run.owner,
                generation: prompt.run.generation,
                placement: NoticePlacement::Direct,
            };
            match self
                .supervisor
                .submit_on_observed_run(request, run, None, Some(on_handoff))
                .await
            {
                Ok(InputAcceptance::Started) => ScheduledSubmission::Started,
                Ok(InputAcceptance::ProviderStarted) => ScheduledSubmission::ProviderStarted,
                Ok(InputAcceptance::Unsent {
                    reason: Some(reason @ RevokeReason::RecordingBehind(_)),
                }) => {
                    // Central's answers have no word for this one.
                    tracing::warn!(
                        reason = %reason.display_detail(),
                        "a scheduled prompt was not sent"
                    );
                    ScheduledSubmission::RecordingBehind
                }
                Ok(InputAcceptance::Unsent { .. }) => ScheduledSubmission::Unsent,
                Ok(InputAcceptance::QueuePlanChanged) => ScheduledSubmission::QueuePlanChanged,
                Ok(InputAcceptance::Queued) => ScheduledSubmission::Queued,
                Ok(InputAcceptance::Steered { .. }) => ScheduledSubmission::Steered,
                Ok(InputAcceptance::Unknown) => ScheduledSubmission::Unknown,
                Err(error)
                    if error.effect == ProviderOperationEffect::None
                        && error.kind
                            == collaboration_protocol::ConversationOperationFailureKind::Busy =>
                {
                    ScheduledSubmission::Busy
                }
                Err(error) => ScheduledSubmission::Failed(error.effect),
            }
        })
    }
}

#[cfg(test)]
#[path = "external_provider_supervisor/provider_schedule_delivery_test.rs"]
mod tests;

pub(crate) fn schedule_executor(
    store: Option<&Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>>,
    supervisor: Option<&Arc<crate::ExternalProviderSupervisor>>,
    route: Option<&Arc<crate::ProviderAcpDeliveryRoute>>,
    hub: Option<&Arc<switchboard_session_events::ProviderSessionEventHub>>,
    native: collaboration_runtime::NativeScheduledPromptRunner,
) -> Arc<dyn ScheduleRunExecutionPort> {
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
    schedule_execution_port(managed, native)
}

#[cfg(test)]
#[path = "provider_schedule_recovery_test.rs"]
mod recovery_tests;
