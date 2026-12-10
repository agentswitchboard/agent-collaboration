//! Stopping one named turn (R68, D46) and "what happened to request X" (R62, R63).
//!
//! A stop is checked against the exact running turn in the same step that claims it, fences
//! the next turn until it settles, and retires any stage of the session. "What happened" is
//! decided by the owner too: it answers from the log, never calls the agent, and the only
//! thing it may write is the retirement of a request with no receipt.

use switchboard_session_calls::RequestStanding;
use switchboard_session_calls::{CommandEnding, RequestStatusOutcome, StageEndReason};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, ReceiptAction, RetiredStageEnd,
    SessionLogEventPayload,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, Sha256Hex, TurnId};

use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_ports::StopOutcome;
use crate::command_steps::CommandStep;
use crate::prompt_delivery::command;

impl CommandCore {
    pub(crate) async fn interrupt(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
        target: &TurnId,
    ) -> CommandEnding {
        let running = self
            .agent
            .live_state(&admitted.log_key)
            .await
            .and_then(|live| live.running_turn);
        if running.as_ref() != Some(target) {
            // The named turn ended; a newer turn is never touched (R68).
            return self
                .refuse(
                    admitted,
                    request_id,
                    digest,
                    CommandRefusalCode::TurnAlreadyEnded,
                )
                .await;
        }
        // R68: the stop retires every stage of the session; none is admitted later.
        state.stages.retain(|_, stage| {
            stage.retire(RetiredStageEnd::Stop);
            false
        });
        if self.writer.recording_cannot_write(&admitted.log_key) {
            // D46, "send the stop once": sent, held in memory, never repeated or replayed.
            state.stop_fence = Some(target.clone());
            state.unrecorded_stops.insert(request_id.to_owned());
            let _ = self.agent.interrupt_turn(&admitted.log_key, target).await;
            return CommandEnding::StopRequestedRecordingUnavailable {
                turn_id: target.clone(),
            };
        }
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: digest.clone(),
            action: ReceiptAction::Interrupt {
                turn_id: target.clone(),
            },
        };
        let claim = self
            .save(
                &admitted.log_key,
                request_id,
                vec![
                    command(CommandEvent::Received { receipt }),
                    command(CommandEvent::Claimed {
                        turn_id: Some(target.clone()),
                        admission_id: self.mint(),
                    }),
                ],
            )
            .await;
        let Ok(numbers) = claim else {
            return crate::refusals::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        self.step(CommandStep::ClaimFlushed);
        let claim_number = numbers.last().copied().unwrap_or_default();
        state.stop_fence = Some(target.clone());
        match self.agent.interrupt_turn(&admitted.log_key, target).await {
            StopOutcome::Sent => {
                let ended = self
                    .save(
                        &admitted.log_key,
                        request_id,
                        vec![command(CommandEvent::Ended {
                            outcome: CommandEndOutcome::Done,
                        })],
                    )
                    .await;
                match ended {
                    Ok(numbers) => CommandEnding::StopRequested {
                        event_number: numbers.last().copied().unwrap_or(claim_number),
                        turn_id: target.clone(),
                    },
                    Err(_) => CommandEnding::MayHaveHappened {
                        event_number: claim_number,
                    },
                }
            }
            outcome @ (StopOutcome::TurnAlreadyEnded | StopOutcome::Unsupported) => {
                state.stop_fence = None;
                let reason = if outcome == StopOutcome::Unsupported {
                    CommandRefusalCode::ContentUnsupported
                } else {
                    CommandRefusalCode::TurnAlreadyEnded
                };
                let saved = self
                    .save(
                        &admitted.log_key,
                        request_id,
                        vec![command(CommandEvent::Ended {
                            outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                        })],
                    )
                    .await;
                CommandEnding::Refused {
                    reason,
                    next: crate::refusals::next_move(reason),
                    event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                    expected_sequence: None,
                }
            }
            StopOutcome::Lost => CommandEnding::MayHaveHappened {
                event_number: claim_number,
            },
        }
    }

    /// One of the four honest answers (R62). Never calls the agent (R63).
    pub(crate) async fn request_status(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request_id: &str,
    ) -> Option<RequestStatusOutcome> {
        if state.unrecorded_stops.contains(request_id) {
            return Some(RequestStatusOutcome::StopMayHaveBeenSent);
        }
        let receipt = match self.writer.receipt(&admitted.log_key, request_id).await {
            Ok(receipt) => receipt,
            Err(_) => return Some(RequestStatusOutcome::CannotTellYet),
        };
        if let Some(receipt) = receipt {
            // Only the request's own sender may settle it.
            if receipt.sender_person_id != admitted.person.as_str() {
                return None;
            }
            if receipt.state == CommandReceiptState::Retired {
                return self.retired_answer(admitted, request_id).await;
            }
            return Some(RequestStatusOutcome::OnRecord {
                event_number: receipt.receipt_event_number,
                standing: RequestStanding::from_receipt(receipt.state),
                refusal: receipt.refusal,
            });
        }
        // No receipt: "not admitted" only after reading the log to its confirmed end with
        // recording not behind, and only once the retirement itself is flushed.
        if self.writer.recording_health(&admitted.log_key).is_behind() {
            return Some(RequestStatusOutcome::CannotTellYet);
        }
        let stage = state
            .stages
            .iter()
            .find(|(_, stage)| stage.request_id() == request_id)
            .map(|(stage_id, _)| stage_id.clone());
        let stage_id = stage.as_ref().and_then(|stage_id| {
            state.stages.remove(stage_id).map(|mut stage| {
                stage.retire(RetiredStageEnd::StatusQuestion);
                stage.stage_id().clone()
            })
        });
        let confirmed_through = admitted.head.newest_event_number;
        let retired = command(CommandEvent::Retired {
            sender: admitted.person.clone(),
            stage_id: stage_id.clone(),
            stage_end: stage_id.as_ref().map(|_| RetiredStageEnd::StatusQuestion),
            router_run_id: self.router_run_id.to_string(),
            confirmed_through,
        });
        if self
            .save(&admitted.log_key, request_id, vec![retired])
            .await
            .is_err()
        {
            return Some(RequestStatusOutcome::CannotTellYet);
        }
        Some(RequestStatusOutcome::NotAdmitted {
            request_id: request_id.parse().ok()?,
            stage_id: stage_id.clone(),
            stage_end_reason: stage_id.map(|_| StageEndReason::StatusQuestion),
            router_run_id: self.router_run_id.clone(),
            confirmed_through,
        })
    }

    /// A retired request reads as the same final "not admitted" every time it is asked.
    async fn retired_answer(
        &self,
        admitted: &Admitted,
        request_id: &str,
    ) -> Option<RequestStatusOutcome> {
        let events = self
            .writer
            .request_events(&admitted.log_key, request_id)
            .await
            .ok()?;
        events.iter().find_map(|event| match &event.record.payload {
            SessionLogEventPayload::Command {
                command:
                    CommandEvent::Retired {
                        stage_id,
                        stage_end,
                        router_run_id,
                        confirmed_through,
                        ..
                    },
            } => Some(RequestStatusOutcome::NotAdmitted {
                request_id: request_id.parse().ok()?,
                stage_id: stage_id.clone(),
                stage_end_reason: stage_end.map(stage_end_reason),
                router_run_id: router_run_id.parse().ok()?,
                confirmed_through: *confirmed_through,
            }),
            _ => None,
        })
    }

    /// The agent's first output carrying a placed request's id: "seen at the agent" (R62).
    pub(crate) async fn output_seen(
        &self,
        admitted_key: &switchboard_session_log::SessionLogKey,
        request_id: &str,
    ) {
        if let Ok(Some(receipt)) = self.writer.receipt(admitted_key, request_id).await
            && receipt.state == CommandReceiptState::Placed
        {
            let _ = self
                .save(
                    admitted_key,
                    request_id,
                    vec![command(CommandEvent::SeenAtAgent)],
                )
                .await;
        }
    }
}

const fn stage_end_reason(end: RetiredStageEnd) -> StageEndReason {
    match end {
        RetiredStageEnd::Stop => StageEndReason::Stop,
        RetiredStageEnd::Cancel => StageEndReason::Cancel,
        RetiredStageEnd::Expiry => StageEndReason::Expiry,
        RetiredStageEnd::RestartSweep => StageEndReason::RestartSweep,
        RetiredStageEnd::StatusQuestion => StageEndReason::StatusQuestion,
    }
}
