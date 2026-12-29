//! Stopping one named turn (R68, D46) and "what happened to request X" (R62, R63).
//!
//! A stop is checked against the exact running turn in the same step that claims it, fences
//! the next turn until it settles, and retires any stage of the session. "What happened" is
//! decided by the owner too: it answers from the log, never calls the agent, and the only
//! thing it may write is the retirement of a request with no receipt.

use crate::owner_state_machine::GateEvent;
use switchboard_session_calls::RequestStanding;
use switchboard_session_calls::{CommandEnding, RequestStatusOutcome, StageEndReason};
use switchboard_session_events::{RecordingBehindReason, SessionLogCommitFailure};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, ReceiptAction, RetiredStageEnd,
    SessionLogEventPayload,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, Sha256Hex, TurnId};

use crate::command_core::{Admitted, CommandCore, EffectCheck, OwnerState, UnrecordedStop};
use crate::command_ports::StopOutcome;
use crate::command_steps::CommandStep;
use crate::command_values::{command, stage_end_reason};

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
            .and_then(|live| live.running_turn().cloned());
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
        // Check 2 (R70): a stop that waited behind another command is checked again before it
        // retires a stage, saves its claim or is sent once.
        if let Some(refused) = self
            .refuse_unless_effect_allowed(admitted, request_id, digest)
            .await
        {
            return refused;
        }
        // R68: the stop retires every stage of the session, giving back what each reserved;
        // none is admitted later.
        self.retire_every_stage(state, RetiredStageEnd::Stop);
        if self.writer.recording_cannot_write(&admitted.log_key) {
            return self
                .send_stop_once(state, admitted, request_id, digest, target)
                .await;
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
        let numbers = match claim {
            Ok(numbers) => numbers,
            // D46: the claim's own save is what found the disk unwritable.
            Err(failure)
                if disk_cannot_write(failure)
                    || self.writer.recording_cannot_write(&admitted.log_key) =>
            {
                self.step(CommandStep::StopClaimSaveFailed);
                return self
                    .send_stop_once(state, admitted, request_id, digest, target)
                    .await;
            }
            Err(_) => {
                return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
            }
        };
        self.step(CommandStep::ClaimFlushed);
        let claim_number = numbers.last().copied().unwrap_or_default();
        // Check 2 once more right before the stop is sent (R70): the claim's save may have
        // outlasted the sender's permission. No fence is set and nothing is sent.
        if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            let reason = CommandRefusalCode::PermissionWithdrawn;
            let saved = self
                .save(
                    &admitted.log_key,
                    request_id,
                    vec![command(CommandEvent::Ended {
                        outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                    })],
                )
                .await;
            return CommandEnding::Refused {
                reason,
                next: crate::command_values::next_move(reason),
                event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                expected_sequence: None,
            };
        }
        match self.stop_fenced_turn(state, admitted, target).await {
            StopOutcome::Sent | StopOutcome::AlreadyStopping => {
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
                    next: crate::command_values::next_move(reason),
                    event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                    expected_sequence: None,
                }
            }
            StopOutcome::Lost => CommandEnding::MayHaveHappened {
                event_number: claim_number,
            },
        }
    }

    /// D46, "send the stop once" while the disk cannot write: the stop is sent, fences the
    /// next turn and is held in memory by its request id, never repeated or replayed, and is
    /// answered as unrecorded. A sender whose permission was withdrawn by then (R70) sends
    /// nothing, sets no fence and holds nothing; the refusal is unrecorded too.
    async fn send_stop_once(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
        target: &TurnId,
    ) -> CommandEnding {
        if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            return crate::command_values::unrecorded(CommandRefusalCode::PermissionWithdrawn);
        }
        state.unrecorded_stops.insert(
            request_id.to_owned(),
            UnrecordedStop {
                sender: admitted.person.clone(),
                content_sha256: digest.clone(),
                turn_id: target.clone(),
            },
        );
        let reason = match self.stop_fenced_turn(state, admitted, target).await {
            StopOutcome::TurnAlreadyEnded => CommandRefusalCode::TurnAlreadyEnded,
            StopOutcome::Unsupported => CommandRefusalCode::ContentUnsupported,
            StopOutcome::Sent | StopOutcome::AlreadyStopping | StopOutcome::Lost => {
                return CommandEnding::StopRequestedRecordingUnavailable {
                    turn_id: target.clone(),
                };
            }
        };
        state.unrecorded_stops.remove(request_id);
        crate::command_values::unrecorded(reason)
    }

    /// Fences the next turn, then stops `target`. A stop that may have reached the turn is
    /// the last word: it takes back every release asked for after an earlier stop (D37). A
    /// refused one changes nothing and leaves an earlier stop's fence in place.
    async fn stop_fenced_turn(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        target: &TurnId,
    ) -> StopOutcome {
        let previous = state.gate.stop_fence.clone();
        state.advance_gate(GateEvent::BeginStopFence(target.clone()));
        let outcome = self.agent.interrupt_turn(&admitted.log_key, target).await;
        match outcome {
            StopOutcome::Sent | StopOutcome::AlreadyStopping | StopOutcome::Lost => {
                state.advance_gate(GateEvent::ConfirmStopFence);
                self.report_wait(
                    &admitted.log_key,
                    Some(switchboard_session_payloads::WaitingReason::StopSettling),
                );
            }
            StopOutcome::TurnAlreadyEnded | StopOutcome::Unsupported => {
                state.advance_gate(GateEvent::RollbackStopFence(previous));
            }
        }
        outcome
    }

    /// One of the four honest answers (R62). Never calls the agent (R63).
    pub(crate) async fn request_status(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request_id: &str,
    ) -> Option<RequestStatusOutcome> {
        if let Some(stop) = state.unrecorded_stops.get(request_id) {
            return (stop.sender == admitted.person)
                .then_some(RequestStatusOutcome::StopMayHaveBeenSent);
        }
        let stage = state
            .stages
            .iter()
            .find(|(_, stage)| stage.request_id() == request_id);
        if stage.is_some_and(|(_, stage)| stage.sender != admitted.person) {
            return None;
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
            let waiting_reason = if matches!(
                receipt.state,
                CommandReceiptState::Queued
                    | CommandReceiptState::Paused
                    | CommandReceiptState::Claimed
            ) {
                let Ok(waiting) = self.writer.waiting_prompts(&admitted.log_key).await else {
                    return Some(RequestStatusOutcome::CannotTellYet);
                };
                waiting
                    .entries
                    .iter()
                    .find(|entry| entry.request_id.as_str() == request_id)
                    .and_then(|entry| {
                        entry.hold_reason.or_else(|| {
                            self.waiting_updates(&admitted.log_key)
                                .borrow()
                                .as_ref()
                                .and_then(|wait| {
                                    (entry.state == switchboard_session_log::WaitingState::Queued)
                                        .then_some(wait.reason)
                                })
                        })
                    })
            } else {
                None
            };
            return Some(RequestStatusOutcome::OnRecord {
                waiting_reason,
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
        let stage = stage.map(|(stage_id, _)| stage_id.clone());
        let stage_id = stage.as_ref().and_then(|stage_id| {
            self.take_stage(state, stage_id).map(|mut stage| {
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

/// Whether a failed save says the disk cannot be written at all (D46's case), as opposed to
/// recording that is only late, recovering or a writer that has stopped.
fn disk_cannot_write(failure: SessionLogCommitFailure) -> bool {
    matches!(
        failure,
        SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Full
                | RecordingBehindReason::Damaged
                | RecordingBehindReason::Unavailable
                | RecordingBehindReason::Busy
        )
    )
}
