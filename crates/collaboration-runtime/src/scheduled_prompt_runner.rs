#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Selects, loads, and observes the exact session turn for a scheduled prompt.

use std::{sync::Arc, time::Duration};

use collaboration_contracts::{SessionEventHub, SessionEventHubError};
use collaboration_protocol::{
    OperationId, ProviderIdentity, ProviderOperationEffect, SessionId, SessionRef,
};
use futures_util::future::BoxFuture;
use provider_session_machines::{
    scheduled_prompt::{ScheduledPromptRefusal, ScheduledPromptRun, scheduled_prompt_run},
    session_lifecycle_machine::SessionLifecycle,
    session_owner::SessionSnapshot,
};
use router_clock::RuntimeClock;
use session_event_model::{InputId, PromptContent, ProviderSubmission, StopReason, TurnOutcome};
use switchboard_session_store_contracts::{SavedSessionCommand, SessionDesiredState};
use workspace_model::s4b_schedule_wire::{ScheduleRunOutcome, StartFailureReason};

use crate::turn_observation::TurnObservation;

const START_OBSERVATION_BUDGET: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduledLoad {
    Ready,
    Missing,
    Unsupported,
    SessionNotFound,
    Blocked,
    Busy,
    InternalFault,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduledSubmission {
    Started,
    ProviderStarted,
    Busy,
    Unsent,
    /// Not sent, because the session log is behind.
    RecordingBehind,
    QueuePlanChanged,
    Queued,
    Steered,
    Unknown,
    Failed(ProviderOperationEffect),
}

pub struct ScheduledPrompt {
    pub operation_id: OperationId,
    pub input_id: InputId,
    pub run: ScheduledPromptRun,
    pub submission: ProviderSubmission,
}

#[derive(Clone, Copy, Debug)]
pub struct ScheduledSessionReadFailed;

pub trait ScheduledSessionBackend: Send + Sync {
    fn saved_state<'call>(
        &'call self,
        session_id: &'call str,
    ) -> BoxFuture<'call, Result<Option<SessionDesiredState>, ScheduledSessionReadFailed>>;
    fn candidates(&self, session: &SessionId) -> Vec<SessionRef>;
    fn snapshot(&self, target: &SessionRef) -> Option<SessionSnapshot>;
    fn recorded<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> BoxFuture<'call, Result<bool, ScheduledSessionReadFailed>>;
    fn load<'call>(&'call self, target: &'call SessionRef) -> BoxFuture<'call, ScheduledLoad>;
    fn submit<'call>(
        &'call self,
        target: &'call SessionRef,
        prompt: ScheduledPrompt,
        on_handoff: &'call (dyn Fn() + Send + Sync),
    ) -> BoxFuture<'call, ScheduledSubmission>;
}

pub use crate::scheduled_prompt_outcomes::ScheduledPromptOutcomes;
use crate::scheduled_prompt_outcomes::{
    ScheduledPromptTier, ScheduledPromptTierOutcome, report_unowned,
};

enum ResolveError {
    NotOwned,
    Refused(StartFailureReason),
}

impl ScheduledPromptTier for ScheduledPromptRunner {
    fn try_execute<'a>(
        &'a self,
        session_id: &'a str,
        instruction: &'a str,
        reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(async move {
            match self.resolve(session_id).await {
                Err(ResolveError::NotOwned) => return ScheduledPromptTierOutcome::NotOwned,
                Err(ResolveError::Refused(reason)) => {
                    reporter
                        .report(ScheduleRunOutcome::StartFailed { reason })
                        .await
                }
                Ok(target) => self.run_owned(target, instruction, reporter).await,
            }
            ScheduledPromptTierOutcome::Handled
        })
    }
}

pub struct ScheduledPromptRunner {
    backend: Arc<dyn ScheduledSessionBackend>,
    hub: Arc<dyn SessionEventHub>,
    clock: Arc<dyn RuntimeClock>,
}

impl ScheduledPromptRunner {
    pub fn new(
        backend: Arc<dyn ScheduledSessionBackend>,
        hub: Arc<dyn SessionEventHub>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            backend,
            hub,
            clock,
        }
    }

    pub async fn execute(
        &self,
        session_id: &str,
        instruction: &str,
        reporter: &dyn ScheduledPromptOutcomes,
    ) {
        if self.try_execute(session_id, instruction, reporter).await
            == ScheduledPromptTierOutcome::NotOwned
        {
            report_unowned(reporter).await;
        }
    }

    async fn run_owned(
        &self,
        target: SessionRef,
        instruction: &str,
        reporter: &dyn ScheduledPromptOutcomes,
    ) {
        let (target, prompt, mut events) = match self.prepare(target, instruction).await {
            Ok(prepared) => prepared,
            Err(reason) => {
                reporter
                    .report(ScheduleRunOutcome::StartFailed { reason })
                    .await;
                return;
            }
        };
        let input = prompt.input_id.clone();
        // A live turn or hub attachment can outlast an explicit close.
        if let Err(reason) = self
            .require_schedulable(&String::from(target.session_id.clone()))
            .await
        {
            reporter
                .report(ScheduleRunOutcome::StartFailed { reason })
                .await;
            return;
        }
        let mark_handoff = || reporter.mark_submission_started();
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let started =
            match submission_evidence(self.backend.submit(&target, prompt, &mark_handoff).await) {
                SubmissionEvidence::Started => {
                    reporter.observe_target(endpoint.clone(), None);
                    reporter
                        .report(ScheduleRunOutcome::TurnAccepted {
                            run_session_id: None,
                            accepted_at: self.clock.utc_now(),
                        })
                        .await;
                    true
                }
                SubmissionEvidence::Unsent(reason) => {
                    reporter
                        .report(ScheduleRunOutcome::StartFailed { reason })
                        .await;
                    return;
                }
                SubmissionEvidence::RecordingBehind => {
                    reporter
                        .report(ScheduleRunOutcome::StartFailed {
                            reason: StartFailureReason::SessionBlocked,
                        })
                        .await;
                    return;
                }
                SubmissionEvidence::Ambiguous => false,
            };

        let observed = router_clock::timeout(
            self.clock.as_ref(),
            START_OBSERVATION_BUDGET,
            events.started(&input),
        )
        .await;
        let Ok(Some(turn)) = observed else {
            if started {
                report_failed(reporter, "Could not observe the scheduled turn.").await;
            }
            return;
        };
        reporter.observe_target(endpoint, Some(turn.clone()));
        if !started {
            reporter
                .report(ScheduleRunOutcome::TurnAccepted {
                    run_session_id: None,
                    accepted_at: self.clock.utc_now(),
                })
                .await;
        }
        let (outcome, run_summary) = if reporter.captures_summary() {
            let (end, summary) = events.ended_with_summary(&turn).await;
            (end, Some(summary))
        } else {
            (events.ended(&turn).await, None)
        };
        match outcome {
            Some(TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            }) => {
                reporter
                    .report(ScheduleRunOutcome::TurnFinished {
                        run_session_id: None,
                        run_summary,
                    })
                    .await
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
    }

    async fn require_schedulable(&self, session_id: &str) -> Result<(), StartFailureReason> {
        if let Some(state) = self
            .backend
            .saved_state(session_id)
            .await
            .map_err(|_| StartFailureReason::InternalFault)?
        {
            state
                .authorize(SavedSessionCommand::Schedule)
                .map_err(|_| StartFailureReason::SessionBlocked)?;
        }
        Ok(())
    }

    async fn resolve(&self, session_id: &str) -> Result<SessionRef, ResolveError> {
        let id = SessionId::try_from(session_id.to_owned()).map_err(|_| ResolveError::NotOwned)?;
        self.require_schedulable(session_id)
            .await
            .map_err(ResolveError::Refused)?;
        let mut found = None;
        for candidate in self.backend.candidates(&id) {
            let live = self.backend.snapshot(&candidate).is_some_and(|snapshot| {
                matches!(snapshot.lifecycle, SessionLifecycle::Live { .. })
            });
            if (live
                || self
                    .backend
                    .recorded(&candidate)
                    .await
                    .map_err(|_| ResolveError::Refused(StartFailureReason::InternalFault))?)
                && found.replace(candidate).is_some()
            {
                return Err(ResolveError::Refused(StartFailureReason::SessionGone));
            }
        }
        found.ok_or(ResolveError::NotOwned)
    }

    async fn prepare(
        &self,
        target: SessionRef,
        instruction: &str,
    ) -> Result<(SessionRef, ScheduledPrompt, TurnObservation<'_>), StartFailureReason> {
        self.require_schedulable(&String::from(target.session_id.clone()))
            .await?;
        match self.backend.load(&target).await {
            ScheduledLoad::Ready => {}
            ScheduledLoad::Missing
            | ScheduledLoad::Unsupported
            | ScheduledLoad::SessionNotFound => return Err(StartFailureReason::SessionGone),
            ScheduledLoad::Blocked => return Err(StartFailureReason::SessionBlocked),
            ScheduledLoad::InternalFault => return Err(StartFailureReason::InternalFault),
            ScheduledLoad::Busy => return Err(StartFailureReason::SessionBusy),
        }
        let snapshot = self
            .backend
            .snapshot(&target)
            .ok_or(StartFailureReason::InternalFault)?;
        let run = scheduled_prompt_run(&snapshot).map_err(|refusal| match refusal {
            ScheduledPromptRefusal::BlockedOnApproval => StartFailureReason::SessionBlocked,
            ScheduledPromptRefusal::Busy => StartFailureReason::SessionBusy,
        })?;
        let Ok(message_board::Identity::Session { session }) =
            ProviderIdentity::Session(target.clone()).to_board_identity()
        else {
            return Err(StartFailureReason::SessionGone);
        };
        let attached = self
            .hub
            .attach(session.clone())
            .await
            .map_err(|error| match error {
                SessionEventHubError::SessionNotFound | SessionEventHubError::Unavailable => {
                    StartFailureReason::InternalFault
                }
            })?;
        let content = PromptContent::text(instruction.to_owned())
            .map_err(|_| StartFailureReason::SessionBlocked)?;
        let now = self.clock.utc_now();
        let seconds =
            u64::try_from(now.timestamp()).map_err(|_| StartFailureReason::InternalFault)?;
        let minted = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            seconds,
            now.timestamp_subsec_nanos(),
        ))
        .to_string();
        let operation_id =
            OperationId::try_from(minted.clone()).map_err(|_| StartFailureReason::InternalFault)?;
        let input_id = InputId::new(minted).map_err(|_| StartFailureReason::InternalFault)?;
        let prompt = ScheduledPrompt {
            operation_id,
            input_id,
            run,
            submission: ProviderSubmission::plain(vec![content]),
        };
        Ok((
            target,
            prompt,
            TurnObservation::new(self.hub.as_ref(), session, attached),
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SubmissionEvidence {
    Started,
    Unsent(StartFailureReason),
    RecordingBehind,
    Ambiguous,
}

fn submission_evidence(receipt: ScheduledSubmission) -> SubmissionEvidence {
    match receipt {
        ScheduledSubmission::Started | ScheduledSubmission::ProviderStarted => {
            SubmissionEvidence::Started
        }
        ScheduledSubmission::RecordingBehind => SubmissionEvidence::RecordingBehind,
        ScheduledSubmission::Busy | ScheduledSubmission::QueuePlanChanged => {
            SubmissionEvidence::Unsent(StartFailureReason::SessionBusy)
        }
        ScheduledSubmission::Unsent
        | ScheduledSubmission::Failed(ProviderOperationEffect::None) => {
            SubmissionEvidence::Unsent(StartFailureReason::InternalFault)
        }
        ScheduledSubmission::Queued
        | ScheduledSubmission::Steered
        | ScheduledSubmission::Unknown
        | ScheduledSubmission::Failed(
            ProviderOperationEffect::Applied | ProviderOperationEffect::Unknown,
        ) => SubmissionEvidence::Ambiguous,
    }
}

async fn report_failed(reporter: &dyn ScheduledPromptOutcomes, detail: &'static str) {
    // Report only Router-authored summaries. Provider text can contain private inputs.
    if let Ok(summary) = detail.to_owned().try_into() {
        reporter.report(ScheduleRunOutcome::failed(summary)).await;
    }
}

#[cfg(test)]
#[path = "scheduled_prompt_runner_test.rs"]
mod tests;
