use crate::command_core::{CommandCore, OwnerState};
#[cfg(feature = "test-support")]
use crate::command_steps::CommandStep;
use crate::command_values::{
    Delivered, Delivery, DeliveryOrigin, DispatchSource, QueueTrigger, command,
};
use crate::owner_state_machine::GateEvent;
use crate::queue_commands::RecordingBlocked;
use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{
    CommandEvent, PromptVerb, QueuePauseReason, SessionLogKey, WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{CommandRefusalCode, TurnId, WaitingReason};

enum QueueWait {
    Reason(WaitingReason),
    AwaitingSnapshot(TurnId),
}

enum QueuedDelivery {
    AgentUnavailable,
    HandBackOwed(Vec<switchboard_session_log::SessionLogEventPayload>),
    TextUnreadable,
    HandedBack {
        reason: CommandRefusalCode,
        paused: Option<QueuePauseReason>,
    },
    Hold {
        reason: WaitingReason,
        hand_back: Option<CommandRefusalCode>,
    },
    NotRecorded(CommandRefusalCode),
    Claimed,
    PauseForAuthority {
        saved: bool,
        retry_after: Option<u64>,
    },
}

impl From<Delivered> for QueuedDelivery {
    fn from(delivered: Delivered) -> Self {
        match delivered {
            Delivered::HandBackOwed(events) => Self::HandBackOwed(events),
            Delivered::AgentUnavailable => Self::AgentUnavailable,
            Delivered::TextUnreadable => Self::TextUnreadable,
            Delivered::HandedBack { paused, reason } => Self::HandedBack { paused, reason },
            Delivered::Hold { reason, hand_back } => Self::Hold { reason, hand_back },
            Delivered::Answered(CommandEnding::MayHaveHappened { .. }) => Self::Hold {
                reason: WaitingReason::MayHaveBeenSent,
                hand_back: None,
            },
            Delivered::Answered(CommandEnding::Refused { reason, .. }) => Self::NotRecorded(reason),
            Delivered::Answered(_) => Self::Claimed,
            Delivered::PauseForAuthority { saved, retry_after } => {
                Self::PauseForAuthority { saved, retry_after }
            }
        }
    }
}

impl CommandCore {
    /// A manual release or deletion must not charge another snapshot wait
    /// while the turn-end watcher is already waiting outside the owner lock.
    pub(crate) async fn dispatch_after_edit(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        trigger: QueueTrigger<'_>,
    ) {
        self.run_dispatch(state, log_key, trigger, DispatchSource::QueueEdit)
            .await;
    }

    /// Runs the named waiting entry, or the first queued one, when the session is idle, no
    /// stop is unsettled and recording is current (R66, R68, D41). Entries that may not run
    /// stay waiting, including any whose sender may no longer drive (R70).
    pub(crate) async fn dispatch_queue(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        trigger: QueueTrigger<'_>,
    ) -> Option<TurnId> {
        self.run_dispatch(state, log_key, trigger, DispatchSource::Observation)
            .await
    }

    async fn run_dispatch(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        trigger: QueueTrigger<'_>,
        source: DispatchSource,
    ) -> Option<TurnId> {
        // Register before any read or save. A recovery between failure and
        // resumption of this task must remain visible to the single listener.
        self.writer.wait_for_recording(log_key);
        let outcome = self.dispatch_pass(state, log_key, trigger, source).await;
        let (reason, unsettled) = match outcome {
            Ok(None) => (None, None),
            Ok(Some(QueueWait::Reason(reason))) => (Some(reason), None),
            Ok(Some(QueueWait::AwaitingSnapshot(turn))) => {
                (Some(WaitingReason::TurnRunning), Some(turn))
            }
            Err(RecordingBlocked) => (Some(WaitingReason::RecordingBehind), None),
        };
        self.report_wait(log_key, reason);
        if !matches!(
            reason,
            Some(WaitingReason::RecordingBehind | WaitingReason::TextUnreadable)
        ) {
            self.writer.clear_recording_wait(log_key);
        }
        #[cfg(feature = "test-support")]
        if reason == Some(WaitingReason::RecordingBehind) {
            self.step(CommandStep::QueueRecordingFailed);
        }
        unsettled
    }

    async fn pause_for_agent(
        &self,
        state: &mut OwnerState,
        key: &SessionLogKey,
    ) -> Result<Option<QueueWait>, RecordingBlocked> {
        state.advance_gate(GateEvent::SetAuthorityWait(None));
        state.advance_gate(GateEvent::SetPause(Some(
            QueuePauseReason::AgentUnavailable,
        )));
        self.settle_queue_obligations(state, key).await?;
        Ok(None)
    }

    async fn dispatch_pass(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        mut trigger: QueueTrigger<'_>,
        source: DispatchSource,
    ) -> Result<Option<QueueWait>, RecordingBlocked> {
        let mut retried = Vec::new();
        loop {
            state.advance_gate(GateEvent::SetAwaitingRecord(false));
            // A pending Central settlement is a recording delay. Never claim through it.
            let record_refusal = match self
                .agent
                .check_saved_state(log_key, crate::SavedSessionCommand::Queue)
                .await
            {
                Ok((_, closed_count)) => {
                    state.advance_gate(GateEvent::ObserveClosedCount(closed_count));
                    None
                }
                Err(
                    reason @ (CommandRefusalCode::SessionEnded
                    | CommandRefusalCode::SessionArchived),
                ) => {
                    self.end_waiting_prompts(state, log_key, reason).await?;
                    return Ok(None);
                }
                Err(CommandRefusalCode::SessionClosed) => {
                    state.advance_gate(GateEvent::OweClosurePause);
                    self.settle_queue_obligations(state, log_key).await?;
                    return Ok(None);
                }
                Err(
                    CommandRefusalCode::RecordingBehind | CommandRefusalCode::SessionStateChanged,
                ) => {
                    state.advance_gate(GateEvent::SetAwaitingRecord(true));
                    return Err(RecordingBlocked);
                }
                Err(CommandRefusalCode::HistoryNotRestored) => {
                    Some(CommandRefusalCode::HistoryNotRestored)
                }
                Err(_) => return Ok(None),
            };
            let can_continue = self.settle_queue_obligations(state, log_key).await?;
            // A concurrent save may have fallen behind while the pause committed.
            if self.writer.recording_health(log_key).is_behind() {
                return Err(RecordingBlocked);
            }
            if !can_continue {
                return Ok(None);
            }
            if self.switch_held(log_key).await {
                return Ok(Some(QueueWait::Reason(WaitingReason::AccountSwitching)));
            }
            if state.gate.stop_fence.is_some() {
                return Ok(Some(QueueWait::Reason(WaitingReason::StopSettling)));
            }
            let mut live = self.agent.live_state(log_key).await;
            // Initial attachment and broadcast lag can both lose the live event.
            // Wait only when this exact turn has a durable end in the current history.
            if matches!(source, DispatchSource::Observation)
                && let Some(turn) = live.as_ref().and_then(|snapshot| snapshot.running_turn())
                && (matches!(trigger, QueueTrigger::TurnEnded(ended) if ended == turn)
                    || self
                        .writer
                        .turn_end_outcome(log_key, turn)
                        .await
                        .map_err(|_| RecordingBlocked)?
                        .is_some())
            {
                let updated = self.live_state_after_turn_end(log_key, turn).await;
                if updated
                    .as_ref()
                    .and_then(|snapshot| snapshot.running_turn())
                    == Some(turn)
                {
                    return Ok(Some(QueueWait::AwaitingSnapshot(turn.clone())));
                }
                live = updated;
            }
            if let Some(snapshot) = &live
                && let Some((ended, ending)) = &snapshot.last_ended
                && (snapshot.running_turn().is_none()
                    || matches!(trigger, QueueTrigger::TurnEnded(id) if id == ended))
            {
                state.advance_gate(GateEvent::SettleTurnEnd(ended.clone(), *ending));
                if !self.settle_queue_obligations(state, log_key).await? {
                    return Ok(None);
                }
            }
            if live.as_ref().is_none_or(|live| !live.loaded) {
                return self.pause_for_agent(state, log_key).await;
            }
            if live
                .as_ref()
                .is_some_and(|live| live.stopping_turn().is_some())
            {
                state.advance_gate(GateEvent::SetAuthorityWait(None));
                return Ok(Some(QueueWait::Reason(WaitingReason::StopSettling)));
            }
            if live.is_some_and(|live| live.running_turn().is_some()) {
                return Ok(Some(QueueWait::Reason(WaitingReason::TurnRunning)));
            }
            if state
                .gate
                .authority_wait
                .is_some_and(|seen| !self.gate.ready_since(seen))
            {
                return Ok(Some(QueueWait::Reason(WaitingReason::CentralUnavailable)));
            }
            state.advance_gate(GateEvent::SetAuthorityWait(None));
            let waiting = self
                .writer
                .waiting_prompts(log_key)
                .await
                .map_err(|_| RecordingBlocked)?;
            let next = waiting.entries.iter().find(|entry| {
                entry.state == WaitingState::Queued
                    && !matches!(trigger, QueueTrigger::Named(id) if entry.request_id.as_str() != id)
            });
            let Some(entry) = next else { return Ok(None) };
            let request_id = entry.request_id.to_string();
            let authority = state.renewals.get(&request_id).unwrap_or(&entry.authority);
            let sender = self
                .writer
                .receipt(log_key, &request_id)
                .await
                .map_err(|_| RecordingBlocked)?
                .map(|receipt| receipt.sender_person_id);
            let Some(sender) = sender.and_then(|sender| sender.parse().ok()) else {
                return Ok(None);
            };
            let mut prompt = entry.prompt.clone();
            prompt.verb = PromptVerb::Start { auto: false };
            let delivered = self
                .deliver(Delivery {
                    log_key: log_key.clone(),
                    request_id: request_id.clone(),
                    sender,
                    prompt,
                    origin: DeliveryOrigin::Waiting {
                        authority,
                        record_refusal,
                        order: entry.order,
                        version: entry.version,
                        retried: &retried,
                    },
                })
                .await;
            match QueuedDelivery::from(delivered) {
                // The turn may have ended, or the log caught up, before the hand-back was
                // saved, and then nothing wakes this queue again. The top of the loop looks
                // at both anew: it waits if one still holds, else tries this entry once more.
                QueuedDelivery::HandBackOwed(events) => {
                    state.pending_hold = Some((entry.request_id.clone(), events));
                    return Err(RecordingBlocked);
                }
                QueuedDelivery::AgentUnavailable => {
                    return self.pause_for_agent(state, log_key).await;
                }
                QueuedDelivery::TextUnreadable => {
                    self.writer.retry_waiting_text(log_key, &entry.request_id);
                    return Ok(Some(QueueWait::Reason(WaitingReason::TextUnreadable)));
                }
                QueuedDelivery::HandedBack {
                    reason:
                        reason
                        @ (CommandRefusalCode::SessionArchived | CommandRefusalCode::SessionEnded),
                    paused: None,
                } => {
                    self.end_waiting_prompts(state, log_key, reason).await?;
                    return Ok(None);
                }
                QueuedDelivery::HandedBack {
                    reason,
                    paused: None,
                } => {
                    retried.push(reason);
                }
                QueuedDelivery::HandedBack {
                    paused: Some(_), ..
                } => return Ok(None),
                QueuedDelivery::Hold { reason, hand_back } => {
                    let mut events = Vec::new();
                    if let Some(code) = hand_back {
                        let entry_version = entry.version.checked_add(1).ok_or(RecordingBlocked)?;
                        events.push(command(CommandEvent::HandedBack {
                            queue_order: entry.order,
                            entry_version,
                            reason: code,
                        }));
                    }
                    events.push(command(CommandEvent::EntryChanged {
                        target_request_id: entry.request_id.clone(),
                        change: WaitingEntryChange::Held { reason },
                    }));
                    state.pending_hold = Some((entry.request_id.clone(), events));
                    if !self.settle_queue_obligations(state, log_key).await? {
                        return Ok(None);
                    }
                    trigger = QueueTrigger::Next;
                    retried.clear();
                }
                QueuedDelivery::NotRecorded(reason) => {
                    // A saved claim already prevents replay. Before a claim, the
                    // same waiting entry needs both its body and authority.
                    tracing::warn!(
                        ?reason,
                        "queued prompt outcome not saved; stopping dispatch"
                    );
                    return Err(RecordingBlocked);
                }
                QueuedDelivery::PauseForAuthority { saved, retry_after } => {
                    state.advance_gate(GateEvent::SetAuthorityWait(retry_after));
                    if !saved && retry_after.is_none() {
                        state.advance_gate(GateEvent::SetPause(Some(
                            QueuePauseReason::ConfirmationNeeded,
                        )));
                        self.settle_queue_obligations(state, log_key).await?;
                    }
                    return Ok(
                        retry_after.map(|_| QueueWait::Reason(WaitingReason::CentralUnavailable))
                    );
                }
                QueuedDelivery::Claimed => {
                    state.renewals.remove(&request_id);
                    return Ok(waiting
                        .entries
                        .iter()
                        .any(|other| {
                            other.request_id != entry.request_id
                                && other.state == WaitingState::Queued
                        })
                        .then_some(QueueWait::Reason(WaitingReason::TurnRunning)));
                }
            }
        }
    }

    /// Releases the bodies a prompt that ended unplaced named, after that ending was flushed.
    pub(crate) async fn release_bodies(&self, parts: &[switchboard_session_log::AdmittedPart]) {
        for part in parts {
            if let switchboard_session_log::AdmittedPart::ByReference { body_ref, .. } = part {
                let _ = self.writer.release_body_blob(&body_ref.blob_id).await;
            }
        }
    }
}
