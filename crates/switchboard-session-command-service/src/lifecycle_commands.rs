//! Non-message commands. Only a confirmed effect earns a terminal receipt.
use crate::command_core::{Admitted, AfterStop, CommandCore, EffectCheck, OwnerState};
use crate::command_ports::{
    AgentLiveState, ArchiveOutcome, CommandSender, CompactOutcome, ControlOutcome, SessionControl,
};
use crate::command_steps::CommandStep;
use crate::command_values::{QueueTrigger, command, unrecorded};
use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, QueuePauseReason, ReceiptAction,
    WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{CommandRefusalCode as Reason, Sha256Hex, TurnId};

impl Admitted {
    fn sender(&self) -> CommandSender {
        if self.fence.ticket.is_none() {
            CommandSender::LocalOwner
        } else {
            CommandSender::Person(self.person.clone())
        }
    }
}
impl OwnerState {
    /// A confirmed close or End has already parked this turn's queue.
    /// Its later turn-end notification must not pause a new release.
    fn settle_closed_turn(&mut self, live: Option<AgentLiveState>) {
        let stopped = self.stop_fence.take();
        let closing_turn = live
            .as_ref()
            .and_then(|snapshot| snapshot.running_turn().cloned())
            .or(stopped)
            .or_else(|| live.and_then(|snapshot| snapshot.last_ended.map(|(turn, _)| turn)));
        if let Some(turn) = closing_turn {
            self.settled_turn = Some(turn);
        }
        self.after_stop = AfterStop::Pause;
        self.pause_owed = None;
    }
}

impl CommandCore {
    pub(crate) async fn claim_action(
        &self,
        admitted: &Admitted,
        id: &str,
        digest: &Sha256Hex,
        action: ReceiptAction,
        turn_id: Option<TurnId>,
    ) -> Result<u64, CommandEnding> {
        if let Some(reason) = self
            .refuse_unless_effect_allowed(admitted, id, digest)
            .await
        {
            return Err(reason);
        }
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: digest.clone(),
            action,
        };
        let numbers = self
            .save(
                &admitted.log_key,
                id,
                vec![
                    command(CommandEvent::Received { receipt }),
                    command(CommandEvent::Claimed {
                        turn_id,
                        admission_id: self.mint(),
                    }),
                ],
            )
            .await
            .map_err(|_| unrecorded(Reason::RecordingBehind))?;
        self.step(CommandStep::ClaimFlushed);
        if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            return Err(self
                .end_claimed_before_effect(admitted, id, Reason::PermissionWithdrawn)
                .await);
        }
        numbers
            .last()
            .copied()
            .ok_or_else(|| unrecorded(Reason::RecordingBehind))
    }

    pub(crate) async fn finish_action(&self, admitted: &Admitted, id: &str) -> Option<u64> {
        self.save(
            &admitted.log_key,
            id,
            vec![command(CommandEvent::Ended {
                outcome: CommandEndOutcome::Done,
            })],
        )
        .await
        .ok()?
        .last()
        .copied()
    }

    pub(crate) async fn compact(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        id: &str,
        digest: &Sha256Hex,
    ) -> CommandEnding {
        let key = &admitted.log_key;
        let live = self.agent.live_state(key).await;
        let refusal = if state.stop_fence.is_some() {
            Some(Reason::StopNotSettled)
        } else if live.as_ref().is_some_and(|s| s.running_turn().is_some()) {
            Some(Reason::TurnRunning)
        } else if live
            .as_ref()
            .is_none_or(|s| s.capabilities.as_ref().is_some_and(|known| !known.compact))
        {
            Some(Reason::CompactUnsupported)
        } else {
            None
        };
        if let Some(reason) = refusal {
            return self.refuse(admitted, id, digest, reason).await;
        }
        let Ok(turn) = self.mint().parse::<TurnId>() else {
            return unrecorded(Reason::RecordingBehind);
        };
        let claim = match self
            .claim_action(
                admitted,
                id,
                digest,
                ReceiptAction::Compact,
                Some(turn.clone()),
            )
            .await
        {
            Ok(n) => n,
            Err(answer) => return answer,
        };
        if let Some(reason) = self.restore_if_unloaded(admitted, live.as_ref()).await {
            return self.end_claimed_before_effect(admitted, id, reason).await;
        }
        if live.as_ref().is_some_and(|s| s.capabilities.is_none()) {
            let restored = self.agent.live_state(key).await;
            let reason = match restored {
                Some(s) if s.running_turn().is_some() => Some(Reason::TurnRunning),
                Some(s) => match s.capabilities {
                    Some(known) if known.compact => None,
                    Some(_) => Some(Reason::CompactUnsupported),
                    None => Some(Reason::HistoryNotRestored),
                },
                None => Some(Reason::HistoryNotRestored),
            };
            if let Some(reason) = reason {
                return self.end_claimed_before_effect(admitted, id, reason).await;
            }
        }
        let after_stop = self.settle_before_start(state, key, live.as_ref()).await;
        if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            return self
                .end_claimed_before_effect(admitted, id, Reason::PermissionWithdrawn)
                .await;
        }
        let unknown = CommandEnding::MayHaveHappened {
            event_number: claim,
        };
        match self
            .agent
            .compact_session(key, &turn, admitted.sender())
            .await
        {
            CompactOutcome::Started { turn_id } if turn_id == turn => {
                if after_stop {
                    state.started_after_stop = Some(turn_id.clone());
                }
                self.finish_action(admitted, id)
                    .await
                    .map_or(unknown, |event_number| CommandEnding::CompactionStarted {
                        event_number,
                        turn_id,
                    })
            }
            CompactOutcome::Unsupported => {
                self.end_claimed_before_effect(admitted, id, Reason::CompactUnsupported)
                    .await
            }
            CompactOutcome::Refused(reason) => {
                self.end_claimed_before_effect(admitted, id, reason).await
            }
            _ => unknown,
        }
    }

    pub(crate) async fn reopen(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        id: &str,
        digest: &Sha256Hex,
        closed_count: Option<u64>,
    ) -> CommandEnding {
        let claim = match self
            .claim_action(admitted, id, digest, ReceiptAction::Reopen, None)
            .await
        {
            Ok(number) => number,
            Err(answer) => return answer,
        };
        let unknown = CommandEnding::MayHaveHappened {
            event_number: claim,
        };
        if let Some(count) = closed_count {
            if !self.park_closed_queue(state, &admitted.log_key).await {
                return unknown;
            }
            state.closures_seen = Some(count);
            if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
                return self
                    .end_claimed_before_effect(admitted, id, Reason::PermissionWithdrawn)
                    .await;
            }
        }
        match self
            .agent
            .save_control(&admitted.log_key, SessionControl::Reopen)
            .await
        {
            ControlOutcome::Saved => self
                .finish_action(admitted, id)
                .await
                .map_or(unknown, |event_number| CommandEnding::Reopened {
                    event_number,
                }),
            ControlOutcome::Lost => unknown,
            ControlOutcome::Refused(reason) => {
                self.end_claimed_before_effect(admitted, id, reason).await
            }
        }
    }

    pub(crate) async fn close_or_archive(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        id: &str,
        digest: &Sha256Hex,
        archive: bool,
    ) -> CommandEnding {
        let key = &admitted.log_key;
        let action = if archive {
            ReceiptAction::Archive
        } else {
            ReceiptAction::Close
        };
        let claim = match self.claim_action(admitted, id, digest, action, None).await {
            Ok(n) => n,
            Err(answer) => return answer,
        };
        let unknown = CommandEnding::MayHaveHappened {
            event_number: claim,
        };
        let Ok(waiting) = self.writer.waiting_prompts(key).await else {
            return unknown;
        };
        let paused_here: Vec<_> = waiting
            .entries
            .into_iter()
            .filter(|entry| entry.state == WaitingState::Queued)
            .map(|entry| entry.request_id)
            .collect();
        let pause = if archive {
            QueuePauseReason::UserInterrupt
        } else {
            QueuePauseReason::SessionClosed
        };
        if waiting.has_queued
            && self
                .save(
                    key,
                    "",
                    vec![command(CommandEvent::QueuePaused {
                        reason: pause,
                        waiting_reason: pause.waiting_reason(),
                    })],
                )
                .await
                .is_err()
        {
            return unknown;
        }
        if waiting.has_queued {
            self.report_wait(key, None);
            self.step(CommandStep::QueueChangeFlushed);
        }
        let live = self.agent.live_state(key).await;
        let refused = if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            Some(Reason::PermissionWithdrawn)
        } else if archive {
            // End owns the permanent transition, including from an already closed state.
            None
        } else {
            match self.agent.save_control(key, SessionControl::Close).await {
                ControlOutcome::Lost => {
                    state.authority_wait = None;
                    state.started_after_stop = None;
                    return unknown;
                }
                ControlOutcome::Refused(reason) => Some(reason),
                ControlOutcome::Saved => None,
            }
        };
        if let Some(reason) = refused {
            if !paused_here.is_empty() {
                // A send-now can leave queued and paused entries together.
                // Restore only the entries changed by this particular pause.
                let releases = paused_here
                    .into_iter()
                    .map(|target_request_id| {
                        command(CommandEvent::EntryChanged {
                            target_request_id,
                            change: WaitingEntryChange::Released,
                        })
                    })
                    .collect();
                if self.save(key, id, releases).await.is_err() {
                    return unknown;
                }
                self.dispatch_queue(state, key, QueueTrigger::Next).await;
            }
            return self.end_claimed_before_effect(admitted, id, reason).await;
        }
        state.authority_wait = None;
        state.started_after_stop = None;
        if archive {
            let Ok(outcome) = self.central.end_session(key, admitted.generation).await else {
                // The turn may still be running. Only its real end can settle a later stop.
                return unknown;
            };
            state.settle_closed_turn(live);
            return match outcome {
                ArchiveOutcome::Archived => self.finish_archive(state, admitted, id, claim).await,
                ArchiveOutcome::EndedElsewhere => {
                    self.end_claimed_before_effect(admitted, id, Reason::SessionEnded)
                        .await
                }
            };
        }
        state.settle_closed_turn(live);
        self.report_wait(key, None);
        self.finish_action(admitted, id)
            .await
            .map_or(unknown, |event_number| CommandEnding::Closed {
                event_number,
            })
    }

    pub(crate) async fn finish_archive(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        id: &str,
        claim: u64,
    ) -> CommandEnding {
        let unknown = CommandEnding::MayHaveHappened {
            event_number: claim,
        };
        let key = &admitted.log_key;
        state.authority_wait = None;
        if self
            .end_waiting_prompts(state, key, Reason::SessionArchived)
            .await
            .is_err()
        {
            return unknown;
        }
        self.finish_action(admitted, id)
            .await
            .map_or(unknown, |event_number| CommandEnding::Archived {
                event_number,
            })
    }

    pub(crate) async fn end_waiting_prompts(
        &self,
        state: &mut OwnerState,
        key: &switchboard_session_log::SessionLogKey,
        reason: Reason,
    ) -> Result<(), crate::queue_commands::RecordingBlocked> {
        use crate::queue_commands::RecordingBlocked;
        self.settle_queue_obligations(state, key).await?;
        let entries = self
            .writer
            .waiting_prompts(key)
            .await
            .map_err(|_| RecordingBlocked)?;

        // The startup sweep reclaims bodies we cannot identify from damaged entries.
        let readable = entries.entries.into_iter().map(|entry| {
            (
                entry.request_id.to_string(),
                Some((entry.prompt.parts, entry.hold_reason)),
            )
        });
        let damaged = entries
            .unreadable_request_ids
            .into_iter()
            .map(|id| (id, None));
        for (request_id, entry) in readable.chain(damaged) {
            let uncertain = match &entry {
                Some((_, reason)) => {
                    *reason == Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent)
                }
                None => self
                    .writer
                    .receipt(key, &request_id)
                    .await
                    .map_err(|_| RecordingBlocked)?
                    .is_some_and(|receipt| {
                        receipt.state == switchboard_session_payloads::CommandReceiptState::Claimed
                    }),
            };
            let ending = if uncertain {
                command(CommandEvent::EntryChanged {
                    target_request_id: request_id.parse().map_err(|_| RecordingBlocked)?,
                    change: WaitingEntryChange::Cancelled,
                })
            } else {
                command(CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                })
            };
            if self.save(key, &request_id, vec![ending]).await.is_err() {
                return Err(RecordingBlocked);
            }
            state.renewals.remove(&request_id);
            if let Some((parts, _)) = entry {
                self.release_bodies(&parts).await;
            }
        }

        self.writer
            .release_ended_files(key)
            .await
            .map_err(|_| RecordingBlocked)?;
        state.authority_wait = None;
        self.report_wait(key, None);
        Ok(())
    }
}
