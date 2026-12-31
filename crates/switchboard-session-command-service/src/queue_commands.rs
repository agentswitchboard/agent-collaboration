//! Changes that name a waiting entry and its version (R67), resuming the queue, and running the
//! next waiting prompt when a turn ends (R66, D37, D41, R70).

use std::time::Duration;

use crate::owner_state_machine::GateEvent;
use switchboard_session_calls::{CommandEnding, QueueChange};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, NewSessionLogEvent, QueueChangeKind,
    QueuePauseReason, ReceiptAction, SessionLogKey, WaitingEntry, WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{
    CommandReceiptState, CommandRefusalCode, Sha256Hex, TurnId, WaitingReason,
};

use crate::command_core::{Admitted, AfterStop, CommandCore, OwnerState};
use crate::command_ports::{AgentLiveState, TurnEnding};
use crate::command_steps::CommandStep;
use crate::command_values::{EntryChange, QueueTrigger, command};
use crate::saved_answer::composer_parts;

pub(crate) struct RecordingBlocked;

impl CommandCore {
    pub(crate) async fn observe_closures(
        &self,
        state: &mut OwnerState,
        key: &SessionLogKey,
        count: u64,
    ) -> bool {
        state.advance_gate(GateEvent::ObserveClosedCount(count));
        if state.pending_hold.is_none()
            && state.gate.pause_owed != Some(QueuePauseReason::SessionClosed)
        {
            return true;
        }
        self.settle_before_command(state, key).await
    }

    /// A close from another door has no command receipt here. Park once at the
    /// saved-state gate, before a queued claim or a command-driven reopen.
    pub(crate) async fn park_closed_queue(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
    ) -> bool {
        state.advance_gate(GateEvent::OweClosurePause);
        self.settle_before_command(state, log_key).await
    }

    async fn settle_before_command(&self, state: &mut OwnerState, log_key: &SessionLogKey) -> bool {
        self.writer.wait_for_recording(log_key);
        match self.settle_queue_obligations(state, log_key).await {
            Err(_) => {
                self.report_wait(log_key, Some(WaitingReason::RecordingBehind));
                return false;
            }
            Ok(false) => {
                self.writer.clear_recording_wait(log_key);
                self.report_wait(log_key, None);
            }
            // The hand-back's own save wakes the listener after this command
            // releases the owner. It may have restored runnable work.
            Ok(true) => {}
        }
        true
    }

    /// Only an explicit release can reload a session. A failed restore must
    /// leave the original queue and versions untouched. Keep the snapshot until
    /// the release commits, including an outside stop not yet seen by the watcher.
    async fn prepare_release(
        &self,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
    ) -> Result<Option<AgentLiveState>, CommandEnding> {
        let live = self.agent.live_state(&admitted.log_key).await;
        if live
            .as_ref()
            .is_none_or(|state| state.running_turn().is_none())
            && let Some(reason) = self.restore_if_unloaded(admitted, live.as_ref()).await
        {
            return Err(self.refuse(admitted, request_id, digest, reason).await);
        }
        if let Some(refused) = self
            .refuse_unless_effect_allowed(admitted, request_id, digest)
            .await
        {
            return Err(refused);
        }
        Ok(live)
    }

    /// Delete, pull back or send now one waiting entry, named with its version (R67).
    pub(crate) async fn change_entry(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
        named: EntryChange,
    ) -> CommandEnding {
        // Check 2 (R70): a change that waited behind another command is checked again.
        if let Some(refused) = self
            .refuse_unless_effect_allowed(admitted, request_id, digest)
            .await
        {
            return refused;
        }
        let EntryChange {
            target,
            expected_version,
            change,
        } = named;
        let target = &target;
        let Ok(waiting) = self.writer.waiting_prompts(&admitted.log_key).await else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        let Some(entry) = waiting
            .entries
            .iter()
            .find(|entry| entry.request_id == *target)
        else {
            // Delete wins only before the claim; after it the answer says where it stands.
            return match self
                .writer
                .receipt(&admitted.log_key, target.as_str())
                .await
            {
                Ok(Some(receipt)) if receipt.state == CommandReceiptState::Claimed => {
                    CommandEnding::BeingDelivered {
                        target_request_id: target.clone(),
                    }
                }
                Ok(Some(receipt))
                    if matches!(
                        receipt.state,
                        CommandReceiptState::Placed
                            | CommandReceiptState::SeenAtAgent
                            | CommandReceiptState::Ended
                    ) =>
                {
                    CommandEnding::AlreadyPlaced {
                        target_request_id: target.clone(),
                    }
                }
                _ => {
                    self.refuse(
                        admitted,
                        request_id,
                        digest,
                        CommandRefusalCode::UnknownEntry,
                    )
                    .await
                }
            };
        };
        if entry.version != expected_version {
            return self
                .refuse(
                    admitted,
                    request_id,
                    digest,
                    CommandRefusalCode::VersionMismatch,
                )
                .await;
        }
        if change == QueueChangeKind::SendNow
            && entry.hold_reason == Some(WaitingReason::MayHaveBeenSent)
        {
            return self
                .refuse(
                    admitted,
                    request_id,
                    digest,
                    CommandRefusalCode::SessionStateChanged,
                )
                .await;
        }
        let mut snapshot = None;
        let mut renewals = Vec::new();
        if change == QueueChangeKind::SendNow {
            renewals = crate::queued_authority::sender_renewals(&admitted.fence, &waiting.entries);
            snapshot = match self.prepare_release(admitted, request_id, digest).await {
                Ok(live) => live,
                Err(refused) => return refused,
            };
            // The stop can already be over even though its event is still in flight.
            // Settle it before composing the named release, so a failed save
            // leaves the pause owed and does not accept the new release.
            if let Some(live) = &snapshot
                && live.running_turn().is_none()
                && let Some((turn, ending)) = &live.last_ended
            {
                state.advance_gate(GateEvent::SettleTurnEnd(turn.clone(), *ending));
            }
        }
        let entry = entry.clone();
        let entry_change = match change {
            QueueChangeKind::Delete => WaitingEntryChange::Cancelled,
            QueueChangeKind::PullBack => WaitingEntryChange::PulledBack,
            QueueChangeKind::SendNow => WaitingEntryChange::Released,
        };
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: digest.clone(),
            action: ReceiptAction::QueueChange {
                target_request_id: target.clone(),
                expected_version,
                change,
            },
        };
        let event = |change| self.writer.new_command_event(request_id, command(change));
        let mut events = vec![event(CommandEvent::Received { receipt })];
        if change == QueueChangeKind::SendNow
            && let Some(reason) = state.gate.pause_owed
        {
            // Stage this release alongside any accepted while the stop was
            // settling. Only the earlier commands survive a failed transaction.
            let mut releases = state.gate.after_stop.clone();
            releases.remember_release(target.as_str(), request_id);
            events.extend(self.pause_events(request_id, reason, &waiting.entries, &releases));
            self.writer.wait_for_recording(&admitted.log_key);
        } else {
            events.push(event(CommandEvent::EntryChanged {
                target_request_id: target.clone(),
                change: entry_change,
            }));
        }
        events.push(event(CommandEvent::Ended {
            outcome: CommandEndOutcome::Done,
        }));
        let Ok(saved) = self
            .writer
            .commit_events(admitted.log_key.clone(), None, events)
            .await
        else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        if change != QueueChangeKind::SendNow
            && !waiting
                .entries
                .iter()
                .any(|other| other.request_id != *target && other.state == WaitingState::Queued)
        {
            state.advance_gate(GateEvent::SetAuthorityWait(None));
            self.report_wait(&admitted.log_key, None);
        }
        self.step(CommandStep::QueueChangeFlushed);
        let event_number = saved.events.last().map_or(0, |event| event.event_number);
        let answer = match change {
            QueueChangeKind::Delete => QueueChange::Deleted,
            QueueChangeKind::PullBack => QueueChange::PulledBack {
                parts: composer_parts(&entry.prompt.parts),
            },
            QueueChangeKind::SendNow => QueueChange::Released,
        };
        match change {
            QueueChangeKind::Delete => {
                state.renewals.remove(target.as_str());
                self.release_bodies(&entry.prompt.parts).await;
            }
            // The pulled-back prompt names its body to the composer, and a repeat of this
            // request names it again (R60, R67), so the body stays readable (R78).
            QueueChangeKind::PullBack => {
                state.renewals.remove(target.as_str());
            }
            QueueChangeKind::SendNow => {
                state.renewals.extend(renewals);
                state.advance_gate(GateEvent::AcceptRelease(snapshot.as_ref().cloned()));
                if state.gate.stop_fence.is_some() {
                    self.report_wait(&admitted.log_key, Some(WaitingReason::StopSettling));
                    state.advance_gate(GateEvent::RememberRelease(
                        target.as_str().to_owned(),
                        request_id.to_owned(),
                    ));
                    return CommandEnding::QueueChanged {
                        event_number,
                        change: answer,
                    };
                }
                state.advance_gate(GateEvent::ResetRelease);
                self.dispatch_after_edit(
                    state,
                    &admitted.log_key,
                    QueueTrigger::Named(target.as_str()),
                )
                .await;
            }
        }
        if change != QueueChangeKind::SendNow
            && (self
                .writer
                .cancel_text_retry(&admitted.log_key, Some(target))
                || state.clear_authority_wait())
        {
            // The next sender may already be known on this same feed snapshot.
            self.dispatch_after_edit(state, &admitted.log_key, QueueTrigger::Next)
                .await;
        }
        CommandEnding::QueueChanged {
            event_number,
            change: answer,
        }
    }

    /// Every paused entry runs again (D35, D37); the first runs now if the session is idle.
    pub(crate) async fn resume_queue(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
    ) -> CommandEnding {
        // Check 2 (R70): a resume that waited behind another command is checked again.
        if let Some(refused) = self
            .refuse_unless_effect_allowed(admitted, request_id, digest)
            .await
        {
            return refused;
        }
        let Ok(waiting) = self.writer.waiting_prompts(&admitted.log_key).await else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        let renewals = crate::queued_authority::sender_renewals(&admitted.fence, &waiting.entries);
        let snapshot = if waiting.entries.is_empty() {
            self.agent.live_state(&admitted.log_key).await
        } else {
            match self.prepare_release(admitted, request_id, digest).await {
                Ok(live) => live,
                Err(refused) => return refused,
            }
        };
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: digest.clone(),
            action: ReceiptAction::ResumeQueue,
        };
        let Ok(numbers) = self
            .save(
                &admitted.log_key,
                request_id,
                vec![
                    command(CommandEvent::Received { receipt }),
                    command(CommandEvent::QueueResumed),
                    command(CommandEvent::Ended {
                        outcome: CommandEndOutcome::Done,
                    }),
                ],
            )
            .await
        else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        state.renewals.extend(renewals);
        state.advance_gate(GateEvent::AcceptRelease(snapshot.as_ref().cloned()));
        state.advance_gate(GateEvent::ResumeQueue);
        self.step(CommandStep::QueueChangeFlushed);
        self.dispatch_after_edit(state, &admitted.log_key, QueueTrigger::Next)
            .await;
        CommandEnding::QueueChanged {
            event_number: numbers.last().copied().unwrap_or_default(),
            change: QueueChange::Resumed,
        }
    }

    /// Bound the time spent holding the command lock. The watcher can keep
    /// listening after the deadline if the saved end still precedes the snapshot.
    pub(crate) async fn live_state_after_turn_end(
        &self,
        log_key: &SessionLogKey,
        ended_turn: &TurnId,
    ) -> Option<AgentLiveState> {
        if let Some(settled) = self.agent.subscribe_turn_settled(log_key, ended_turn) {
            let _ =
                router_clock::timeout(self.clock.as_ref(), Duration::from_secs(5), settled).await;
        }
        self.agent.live_state(log_key).await
    }

    /// A turn ended (the hub saw it): a stop it settles lifts the fence and parks the waiting
    /// prompts until someone sends (D37); an ordinary end runs the next waiting prompt (R66).
    pub(crate) async fn turn_ended(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        turn_id: &TurnId,
    ) -> Option<TurnId> {
        // A local fence is conclusive even if the agent is gone. Remember an
        // outside stop before recording can block dispatch and a later end
        // can replace this turn in the live snapshot.
        let fenced = state.gate.stop_fence.as_ref() == Some(turn_id);
        let cancelled = if fenced {
            true
        } else {
            let live = self.live_state_after_turn_end(log_key, turn_id).await;
            if live.as_ref().and_then(AgentLiveState::running_turn) == Some(turn_id) {
                // The bounded wait expired. Do not spend a second budget on this event.
                self.report_wait(
                    log_key,
                    Some(switchboard_session_payloads::WaitingReason::TurnRunning),
                );
                return Some(turn_id.clone());
            }
            matches!(live.and_then(|live| live.last_ended),
                Some((ended, TurnEnding::Cancelled)) if &ended == turn_id)
        };
        if cancelled {
            state.advance_gate(GateEvent::SettleTurnEnd(
                turn_id.clone(),
                TurnEnding::Cancelled,
            ));
        }
        self.dispatch_queue(state, log_key, QueueTrigger::TurnEnded(turn_id))
            .await
    }

    /// Settle the idle snapshot without dispatching ahead of a direct start.
    /// A failed pause remains owed and keeps its recording wake.
    pub(crate) async fn settle_before_start(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        live: Option<&AgentLiveState>,
    ) -> bool {
        let Some((ended, ending)) = live.and_then(|live| live.last_ended.as_ref()) else {
            return false;
        };
        if state.gate.settled_turn.as_ref() == Some(ended) {
            return false;
        }
        state.advance_gate(GateEvent::SettleTurnEnd(ended.clone(), *ending));
        if *ending != TurnEnding::Cancelled {
            return false;
        }
        self.writer.wait_for_recording(log_key);
        if self.settle_queue_obligations(state, log_key).await.is_ok() {
            self.writer.clear_recording_wait(log_key);
        } else {
            self.report_wait(log_key, Some(WaitingReason::RecordingBehind));
        }
        true
    }

    /// The pause and each named release are one save. Preserve the request
    /// that authorized each release, including an earlier one during the stop.
    fn pause_events(
        &self,
        request_id: &str,
        reason: QueuePauseReason,
        waiting: &[WaitingEntry],
        after_stop: &AfterStop,
    ) -> Vec<NewSessionLogEvent> {
        let mut events = vec![self.writer.new_command_event(
            request_id,
            command(CommandEvent::QueuePaused {
                reason,
                waiting_reason: reason.waiting_reason(),
            }),
        )];
        if let AfterStop::Named(releases) = after_stop {
            for entry in waiting {
                if let Some(request) = releases.get(entry.request_id.as_str()) {
                    events.push(self.writer.new_command_event(
                        request,
                        command(CommandEvent::EntryChanged {
                            target_request_id: entry.request_id.clone(),
                            change: WaitingEntryChange::Released,
                        }),
                    ));
                }
            }
        }
        events
    }

    /// The caller records any new pause first. Return a missing entry before
    /// reading the queue to pause it. Clear each debt only after its own save.
    /// Dispatch can continue unless a pause left the whole queue parked.
    pub(crate) async fn settle_queue_obligations(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
    ) -> Result<bool, RecordingBlocked> {
        if state.pending_hold.is_none() && state.gate.pause_owed.is_none() {
            return Ok(true);
        }
        if self.writer.recording_health(log_key).is_behind() {
            return Err(RecordingBlocked);
        }
        if state.pending_hold.is_some()
            && state.gate.pause_owed.is_none()
            && let Some(live) = self.agent.live_state(log_key).await
            && live.running_turn().is_none()
            && let Some((ended, TurnEnding::Cancelled)) = live.last_ended
        {
            state.advance_gate(GateEvent::SettleTurnEnd(ended, TurnEnding::Cancelled));
        }
        if let Some((id, events)) = &state.pending_hold {
            self.save(log_key, id.as_str(), events.clone())
                .await
                .map_err(|_| RecordingBlocked)?;
            state.renewals.remove(id.as_str());
            state.pending_hold = None;
            self.step(CommandStep::QueueChangeFlushed);
        }
        let Some(reason) = state.gate.pause_owed else {
            return Ok(true);
        };
        let Ok(waiting) = self.writer.waiting_prompts(log_key).await else {
            tracing::warn!(?reason, "cannot read waiting prompts to pause them");
            return Err(RecordingBlocked);
        };
        let mut released = false;
        if waiting.has_queued {
            let releases =
                if reason == QueuePauseReason::UserInterrupt && state.gate.stop_fence.is_none() {
                    &state.gate.after_stop
                } else {
                    &AfterStop::Pause
                };
            let events = self.pause_events("", reason, &waiting.entries, releases);
            released = events.len() > 1;
            if self
                .writer
                .commit_events(log_key.clone(), None, events)
                .await
                .is_err()
            {
                tracing::warn!(
                    ?reason,
                    "queue pause not saved; automatic delivery remains blocked"
                );
                return Err(RecordingBlocked);
            }
            self.writer.cancel_text_retry(log_key, None);
            self.step(CommandStep::QueueChangeFlushed);
        }
        state.advance_gate(GateEvent::SetPause(None));
        if state.gate.stop_fence.is_none() {
            state.advance_gate(GateEvent::ResetRelease);
        }
        Ok(released)
    }
}
