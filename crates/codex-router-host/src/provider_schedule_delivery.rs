#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes a scheduled prompt on the exact managed provider session.

use std::{sync::Arc, time::Duration};

use collaboration_contracts::{LoadPolicy, SessionEventAttachment, SessionEventHub};
use collaboration_protocol::{
    OperationId, ProviderIdentity, ProviderOperationEffect, SessionId as ProviderSessionId,
    SessionRef as ProviderSessionRef,
};
use collaboration_runtime::turn_observation::TurnObservation;
use provider_session_machines::{
    scheduled_prompt::{ScheduledPromptRefusal, scheduled_prompt_run},
    session_lifecycle_machine::SessionLifecycle,
};
use session_event_model::{InputId, PromptContent, ProviderSubmission, TurnOutcome};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleRunOutcome, SessionId, StartFailureReason, StartScheduleRun,
};
use switchboard_message_custody::handover_notice::NoticeAttemptId;
use switchboard_message_system::schedule_run_port::{
    ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter,
};

use crate::external_provider_supervisor::PromptBusyPolicy;
use crate::{ExternalProviderSupervisor, ProviderPromptContentsRequest};
use crate::{
    LiveSessionOwnershipCheck,
    provider_acp_session_loading::{
        ProviderSessionLoadOutcome, ProviderSessionLoadRejection, ensure_provider_session_loaded,
    },
    session_owner_calls::InputAcceptance,
    session_owner_notice::{NoticePlacement, NoticeRun},
};

const START_OBSERVATION_BUDGET: Duration = Duration::from_secs(30);

struct ManagedAcpScheduleAdapter {
    supervisor: Arc<ExternalProviderSupervisor>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    hub: Arc<dyn SessionEventHub>,
}

pub(crate) fn schedule_execution_port(
    supervisor: Arc<ExternalProviderSupervisor>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    hub: Arc<dyn SessionEventHub>,
) -> Arc<dyn ScheduleRunExecutionPort> {
    Arc::new(ManagedAcpScheduleAdapter {
        supervisor,
        ownership,
        hub,
    })
}

impl ManagedAcpScheduleAdapter {
    async fn resolve(&self, id: SessionId) -> Result<ProviderSessionRef, StartFailureReason> {
        let session_id = ProviderSessionId::try_from(id.as_str().to_owned())
            .map_err(|_| StartFailureReason::SessionGone)?;
        let candidates = self.supervisor.schedule_targets(session_id);
        let store = self.supervisor.schedule_store();
        let mut found = None;
        for target in candidates {
            let live = self
                .supervisor
                .owner_session_snapshot(&target)
                .is_some_and(|snapshot| {
                    matches!(snapshot.lifecycle, SessionLifecycle::Live { .. })
                });
            let exists = if live {
                true
            } else {
                store
                    .lock()
                    .await
                    .session_record(&target)
                    .await
                    .map_err(|_| StartFailureReason::SessionBusy)?
                    .is_some()
            };
            if exists && found.replace(target).is_some() {
                return Err(StartFailureReason::SessionGone);
            }
        }
        found.ok_or(StartFailureReason::SessionGone)
    }

    async fn prepare(&self, start: StartScheduleRun) -> Result<PreparedPrompt, StartFailureReason> {
        let target = self.resolve(start.session_id).await?;
        load_result(
            ensure_provider_session_loaded(
                &self.supervisor,
                self.supervisor.schedule_store(),
                self.ownership.as_ref(),
                &target,
                LoadPolicy::MayLoad,
            )
            .await,
        )?;
        let snapshot = self
            .supervisor
            .owner_session_snapshot(&target)
            .ok_or(StartFailureReason::SessionBusy)?;
        let eligible = scheduled_prompt_run(&snapshot).map_err(|refusal| match refusal {
            ScheduledPromptRefusal::BlockedOnApproval => StartFailureReason::SessionBlocked,
            ScheduledPromptRefusal::Busy => StartFailureReason::SessionBusy,
        })?;
        let run = NoticeRun {
            owner: eligible.owner,
            generation: eligible.generation,
            placement: NoticePlacement::Direct,
        };

        let record = self
            .supervisor
            .schedule_store()
            .lock()
            .await
            .session_record(&target)
            .await
            .map_err(|_| StartFailureReason::SessionBusy)?
            .ok_or(StartFailureReason::SessionGone)?;
        let Ok(message_board::Identity::Session { session }) =
            ProviderIdentity::Session(target.clone()).to_board_identity()
        else {
            return Err(StartFailureReason::SessionGone);
        };
        let events = self
            .hub
            .attach(session.clone())
            .await
            .map_err(|_| StartFailureReason::SessionBusy)?;
        let clock = self.supervisor.clock();
        let attempt = String::from(NoticeAttemptId::mint(clock.utc_now()));
        let operation_id =
            OperationId::try_from(attempt.clone()).map_err(|_| StartFailureReason::SessionBusy)?;
        let input_id = InputId::new(attempt).map_err(|_| StartFailureReason::SessionBusy)?;
        let content = PromptContent::text(start.frozen_instruction.as_str().to_owned())
            .map_err(|_| StartFailureReason::SessionBlocked)?;
        let submission = ProviderPromptContentsRequest {
            operation_id,
            input_id: input_id.clone(),
            target,
            requested_by: record.created_by,
            approver: record.approver,
            input: acp_client_runtime::ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
                content,
            ])),
            busy: PromptBusyPolicy::RefuseBusy,
        };
        Ok(PreparedPrompt {
            submission,
            run,
            input_id,
            session,
            events,
        })
    }
}

struct PreparedPrompt {
    submission: ProviderPromptContentsRequest,
    run: NoticeRun,
    input_id: InputId,
    session: message_board::SessionRef,
    events: SessionEventAttachment,
}

impl ScheduleRunExecutionPort for ManagedAcpScheduleAdapter {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            let PreparedPrompt {
                submission,
                run,
                input_id,
                session,
                events,
            } = match self.prepare(start).await {
                Ok(prompt) => prompt,
                Err(reason) => {
                    reporter
                        .report(ScheduleRunOutcome::StartFailed { reason })
                        .await;
                    return;
                }
            };
            let reply = self
                .supervisor
                .submit_on_observed_run(submission, run, None)
                .await;
            let clock = self.supervisor.clock();
            let accepted_at = clock.utc_now();
            let proved_started = match reply {
                Ok(InputAcceptance::Started | InputAcceptance::ProviderStarted) => true,
                Ok(InputAcceptance::Unsent { .. } | InputAcceptance::QueuePlanChanged)
                | Err(collaboration_protocol::ConversationOperationFailure {
                    effect: ProviderOperationEffect::None,
                    ..
                }) => {
                    reporter
                        .report(ScheduleRunOutcome::StartFailed {
                            reason: StartFailureReason::SessionBusy,
                        })
                        .await;
                    return;
                }
                // The provider may already have taken the prompt. Look for its exact input
                // before publishing acceptance. A retryable refusal would risk a second turn.
                Ok(
                    InputAcceptance::Unknown
                    | InputAcceptance::Queued
                    | InputAcceptance::Steered { .. },
                )
                | Err(_) => false,
            };
            if proved_started {
                reporter
                    .report(ScheduleRunOutcome::TurnAccepted { accepted_at })
                    .await;
            }
            let mut events = TurnObservation::new(self.hub.as_ref(), session, events);
            let observed = router_clock::timeout(
                clock.as_ref(),
                START_OBSERVATION_BUDGET,
                events.started(&input_id),
            )
            .await;
            let turn_id = match observed {
                Ok(Some(turn)) => turn,
                Ok(None) | Err(_) => {
                    if proved_started {
                        report_failed(reporter, "Could not observe the scheduled turn.").await;
                    }
                    return;
                }
            };
            if !proved_started {
                reporter
                    .report(ScheduleRunOutcome::TurnAccepted {
                        accepted_at: clock.utc_now(),
                    })
                    .await;
            }
            match events.ended(&turn_id).await {
                Some(TurnOutcome::Ended {
                    stop_reason: session_event_model::StopReason::EndTurn,
                    local_cause: None,
                }) => {
                    reporter.report(ScheduleRunOutcome::TurnFinished {}).await;
                }
                Some(TurnOutcome::Ended { .. }) => {
                    report_failed(reporter, "The scheduled turn stopped before completing.").await
                }
                Some(TurnOutcome::Lost { .. }) | None => {
                    report_failed(
                        reporter,
                        "The provider session ended before the scheduled turn completed.",
                    )
                    .await
                }
            }
        })
    }
}

fn load_result(outcome: ProviderSessionLoadOutcome) -> Result<(), StartFailureReason> {
    match outcome {
        ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded => Ok(()),
        ProviderSessionLoadOutcome::MissingRecord
        | ProviderSessionLoadOutcome::UnsupportedLoad
        | ProviderSessionLoadOutcome::Rejected {
            reason: ProviderSessionLoadRejection::SessionNotFound { .. },
            ..
        } => Err(StartFailureReason::SessionGone),
        ProviderSessionLoadOutcome::LiveElsewhere
        | ProviderSessionLoadOutcome::Unavailable { .. }
        | ProviderSessionLoadOutcome::ClosedWhileLoading { .. }
        | ProviderSessionLoadOutcome::NotLoaded
        | ProviderSessionLoadOutcome::Rejected {
            reason: ProviderSessionLoadRejection::ProviderRejected { .. },
            ..
        } => Err(StartFailureReason::SessionBusy),
    }
}

async fn report_failed(reporter: &dyn ScheduleRunReporter, detail: &'static str) {
    // Publish only Router-authored summaries. Provider text can contain secrets or local ids.
    if let Ok(summary) = detail.to_owned().try_into() {
        reporter
            .report(ScheduleRunOutcome::TurnFailed { summary })
            .await;
    }
}

#[cfg(test)]
#[path = "external_provider_supervisor/provider_schedule_delivery_test.rs"]
mod tests;
