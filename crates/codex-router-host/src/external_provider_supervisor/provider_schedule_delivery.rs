#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes a scheduled prompt on the exact managed provider session.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use collaboration_contracts::{HubEvent, LoadPolicy, SessionEventAttachment, SessionEventHub};
use collaboration_protocol::{
    OperationId, ProviderIdentity, ProviderOperationEffect, SessionId as ProviderSessionId,
    SessionRef as ProviderSessionRef,
};
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle, session_owner::SessionSnapshot,
    session_turn_machine::SessionTurn,
};
use session_event_model::{
    InputId, InteractionKind, PromptContent, ProviderSubmission, SessionEvent, SessionState,
    TurnOutcome,
};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleRunOutcome, SessionId, StartFailureReason, StartScheduleRun,
};
use switchboard_message_custody::handover_notice::NoticeAttemptId;
use switchboard_message_system::schedule_run_port::{
    ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter,
};

use super::super::{ExternalProviderSupervisor, PromptBusyPolicy, ProviderPromptContentsRequest};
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

impl ExternalProviderSupervisor {
    pub(crate) fn schedule_execution_port(
        self: &Arc<Self>,
        ownership: Arc<dyn LiveSessionOwnershipCheck>,
        hub: Arc<dyn SessionEventHub>,
    ) -> Arc<dyn ScheduleRunExecutionPort> {
        Arc::new(ManagedAcpScheduleAdapter {
            supervisor: self.clone(),
            ownership,
            hub,
        })
    }
}

impl ManagedAcpScheduleAdapter {
    async fn resolve(&self, id: SessionId) -> Result<ProviderSessionRef, StartFailureReason> {
        let session_id = ProviderSessionId::try_from(id.as_str().to_owned())
            .map_err(|_| StartFailureReason::SessionGone)?;
        let candidates = self
            .supervisor
            .inner
            .bindings
            .iter()
            .filter(|(_, binding)| !binding.retirement.is_cancelled())
            .map(|(endpoint, _)| ProviderSessionRef {
                endpoint: endpoint.clone(),
                session_id: session_id.clone(),
            });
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
                self.supervisor
                    .inner
                    .store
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
                &self.supervisor.inner.store,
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
        let run = idle_run(&snapshot)?;

        let record = self
            .supervisor
            .inner
            .store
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
        let clock = &self.supervisor.inner.clock;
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
            let clock = self.supervisor.inner.clock.as_ref();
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
            let mut events = TurnEvents::new(self.hub.as_ref(), session, events);
            let start_observation = events.next(|event| {
                if let SessionEvent::TurnStarted {
                    turn_id,
                    input_id: observed,
                } = event
                    && observed == &input_id
                {
                    return Some(turn_id.clone());
                }
                None
            });
            let observed =
                router_clock::timeout(clock, START_OBSERVATION_BUDGET, start_observation).await;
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
            match events.next(|event| terminal_event(event, &turn_id)).await {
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

fn idle_run(snapshot: &SessionSnapshot) -> Result<NoticeRun, StartFailureReason> {
    if matches!(&snapshot.projection.state, SessionState::RequiresAction { pending }
        if pending.iter().any(|interaction| interaction.kind() == InteractionKind::Approval))
    {
        return Err(StartFailureReason::SessionBlocked);
    }
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        return Err(StartFailureReason::SessionBusy);
    };
    if snapshot.turn != SessionTurn::Idle || snapshot.foreground.is_some() {
        return Err(StartFailureReason::SessionBusy);
    }
    Ok(NoticeRun {
        owner: snapshot.owner,
        generation,
        placement: NoticePlacement::Direct,
    })
}

struct TurnEvents<'hub> {
    hub: &'hub dyn SessionEventHub,
    session: message_board::SessionRef,
    epoch: u64,
    after: u64,
    replay: VecDeque<HubEvent>,
    receiver: tokio::sync::broadcast::Receiver<HubEvent>,
}

impl<'hub> TurnEvents<'hub> {
    fn new(
        hub: &'hub dyn SessionEventHub,
        session: message_board::SessionRef,
        events: SessionEventAttachment,
    ) -> Self {
        Self {
            hub,
            session,
            epoch: events.epoch,
            after: events.latest_issued_sequence,
            replay: VecDeque::new(),
            receiver: events.receiver,
        }
    }

    async fn next<T>(&mut self, inspect: impl Fn(&SessionEvent) -> Option<T>) -> Option<T> {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            let event = match self.replay.pop_front() {
                Some(event) => event,
                None => match self.receiver.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_)) => {
                        let attached = self.hub.attach(self.session.clone()).await.ok()?;
                        if attached.epoch != self.epoch {
                            return None;
                        }
                        self.replay = attached.snapshot.into();
                        self.receiver = attached.receiver;
                        continue;
                    }
                    Err(RecvError::Closed) => return None,
                },
            };
            if matches!(event.event, SessionEvent::ResyncRequired { .. }) {
                return None;
            }
            if event.sequence <= self.after {
                continue;
            }
            self.after = event.sequence;
            if let Some(found) = inspect(&event.event) {
                return Some(found);
            }
            if matches!(
                event.event,
                SessionEvent::StateChanged {
                    state: SessionState::Closed | SessionState::Unloaded
                }
            ) {
                return None;
            }
        }
    }
}

fn terminal_event(event: &SessionEvent, expected_turn: &str) -> Option<TurnOutcome> {
    if let SessionEvent::TurnEnded { turn_id, outcome } = event
        && turn_id == expected_turn
    {
        Some(outcome.clone())
    } else {
        None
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
#[path = "provider_schedule_delivery_test.rs"]
mod tests;
