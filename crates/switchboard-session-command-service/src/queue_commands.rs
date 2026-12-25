//! Changes that name a waiting entry and its version (R67), resuming the queue, and running the
//! next waiting prompt when a turn ends (R66, D37, D41, R70).

use switchboard_session_calls::{CommandEnding, QueueChange};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, PromptVerb, QueueChangeKind, QueuePauseReason,
    ReceiptAction, SessionLogKey, WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, Sha256Hex, TurnId};

use crate::command_core::{Admitted, AfterStop, CommandCore, OwnerState};
use crate::command_steps::CommandStep;
use crate::command_values::{Delivered, Delivery, DeliveryOrigin, EntryChange, command};
use crate::queued_authority::restored_fence;
use crate::saved_answer::composer_parts;

enum QueuedDelivery {
    HandedBack { paused: Option<QueuePauseReason> },
    RefusalSaved,
    NotRecorded(CommandRefusalCode),
    Claimed,
    PauseForAuthority,
}

impl From<Delivered> for QueuedDelivery {
    fn from(delivered: Delivered) -> Self {
        match delivered {
            Delivered::HandedBack { paused, .. } => Self::HandedBack { paused },
            Delivered::Answered(CommandEnding::Refused {
                event_number: Some(_),
                ..
            }) => Self::RefusalSaved,
            Delivered::Answered(CommandEnding::Refused {
                reason,
                event_number: None,
                ..
            }) => Self::NotRecorded(reason),
            Delivered::Answered(_) => Self::Claimed,
            Delivered::PauseForAuthority => Self::PauseForAuthority,
        }
    }
}

impl CommandCore {
    /// Only an explicit release can reload a session. A failed restore must
    /// leave the original queue and versions untouched. Answers the turn that is being
    /// stopped, which another client may have asked for without this owner hearing of it.
    async fn prepare_release(
        &self,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
    ) -> Result<Option<TurnId>, CommandEnding> {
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
        Ok(live.and_then(|state| state.stopping_turn().cloned()))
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
        let mut stopping = None;
        if change == QueueChangeKind::SendNow {
            stopping = match self.prepare_release(admitted, request_id, digest).await {
                Ok(stopping) => stopping,
                Err(refused) => return refused,
            };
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
        let mut events = vec![command(CommandEvent::Received { receipt })];
        // A named release must not release its neighbours. Park them in the same
        // save, before releasing the entry whose version we just checked.
        if change == QueueChangeKind::SendNow
            && let Some(reason) = state.pause_owed
        {
            events.push(command(CommandEvent::QueuePaused { reason }));
        }
        events.push(command(CommandEvent::EntryChanged {
            target_request_id: target.clone(),
            change: entry_change,
        }));
        events.push(command(CommandEvent::Ended {
            outcome: CommandEndOutcome::Done,
        }));
        let saved = self.save(&admitted.log_key, request_id, events).await;
        let Ok(numbers) = saved else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        self.step(CommandStep::QueueChangeFlushed);
        let event_number = numbers.last().copied().unwrap_or_default();
        let answer = match change {
            QueueChangeKind::Delete => QueueChange::Deleted,
            QueueChangeKind::PullBack => QueueChange::PulledBack {
                parts: composer_parts(&entry.prompt.parts),
            },
            QueueChangeKind::SendNow => QueueChange::Released,
        };
        match change {
            QueueChangeKind::Delete => {
                state.queued_fences.remove(target.as_str());
                self.release_bodies(&entry.prompt.parts).await;
            }
            // The pulled-back prompt names its body to the composer, and a repeat of this
            // request names it again (R60, R67), so the body stays readable (R78).
            QueueChangeKind::PullBack => {
                state.queued_fences.remove(target.as_str());
            }
            QueueChangeKind::SendNow => {
                state.pause_owed = None;
                state.stop_fence = state.stop_fence.take().or(stopping);
                if state.stop_fence.is_some() {
                    if matches!(state.after_stop, AfterStop::Pause) {
                        state.after_stop = AfterStop::Named(Default::default());
                    }
                    if let AfterStop::Named(releases) = &mut state.after_stop {
                        releases.insert(target.to_string(), request_id.to_owned());
                    }
                    return CommandEnding::QueueChanged {
                        event_number,
                        change: answer,
                    };
                }
                state.after_stop = AfterStop::Pause;
                self.dispatch_named(state, &admitted.log_key, Some(target.as_str()))
                    .await;
            }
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
        let mut stopping = None;
        if !waiting.entries.is_empty() {
            stopping = match self.prepare_release(admitted, request_id, digest).await {
                Ok(stopping) => stopping,
                Err(refused) => return refused,
            };
        }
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
        state.pause_owed = None;
        state.stop_fence = state.stop_fence.take().or(stopping);
        state.after_stop = if state.stop_fence.is_some() {
            AfterStop::Resume
        } else {
            AfterStop::Pause
        };
        self.step(CommandStep::QueueChangeFlushed);
        self.dispatch_named(state, &admitted.log_key, None).await;
        CommandEnding::QueueChanged {
            event_number: numbers.last().copied().unwrap_or_default(),
            change: QueueChange::Resumed,
        }
    }

    /// A turn ended (the hub saw it): a stop it settles lifts the fence and parks the waiting
    /// prompts until someone sends (D37); an ordinary end runs the next waiting prompt (R66).
    pub(crate) async fn turn_ended(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        turn_id: &TurnId,
    ) {
        if state.settled_turn.as_ref() == Some(turn_id) {
            self.dispatch_named(state, log_key, None).await;
            return;
        }
        state.settled_turn = Some(turn_id.clone());
        let stopped = state.stop_fence.as_ref() == Some(turn_id);
        if stopped
            || self.agent.turn_ending(log_key, turn_id)
                == Some(crate::command_ports::TurnEnding::Cancelled)
        {
            if stopped {
                state.stop_fence = None;
                if matches!(state.after_stop, AfterStop::Resume) {
                    state.after_stop = AfterStop::Pause;
                    self.dispatch_named(state, log_key, None).await;
                    return;
                }
            }
            state.pause_owed = Some(QueuePauseReason::UserInterrupt);
            if self.flush_owed_pause(state, log_key).await {
                self.dispatch_named(state, log_key, None).await;
            }
            return;
        }
        self.dispatch_named(state, log_key, None).await;
    }

    /// Set the obligation before awaiting either store call. Restart recovery
    /// independently parks every waiting entry before commands are served.
    /// Returns true only when the save also released a requested entry.
    async fn flush_owed_pause(&self, state: &mut OwnerState, log_key: &SessionLogKey) -> bool {
        let Some(reason) = state.pause_owed else {
            return false;
        };
        let Ok(waiting) = self.writer.waiting_prompts(log_key).await else {
            self.writer.wait_for_recording(log_key);
            tracing::warn!(?reason, "cannot read waiting prompts to pause them");
            return false;
        };
        let mut released = false;
        if waiting.has_queued {
            let mut events = vec![
                self.writer
                    .new_command_event("", command(CommandEvent::QueuePaused { reason })),
            ];
            if reason == QueuePauseReason::UserInterrupt
                && state.stop_fence.is_none()
                && let AfterStop::Named(releases) = &state.after_stop
            {
                for entry in &waiting.entries {
                    if let Some(request) = releases.get(entry.request_id.as_str()) {
                        events.push(self.writer.new_command_event(
                            request,
                            command(CommandEvent::EntryChanged {
                                target_request_id: entry.request_id.clone(),
                                change: WaitingEntryChange::Released,
                            }),
                        ));
                        released = true;
                    }
                }
            }
            if self
                .writer
                .commit_events(log_key.clone(), None, events)
                .await
                .is_err()
            {
                self.writer.wait_for_recording(log_key);
                tracing::warn!(
                    ?reason,
                    "queue pause not saved; automatic delivery remains blocked"
                );
                return false;
            }
            self.step(CommandStep::QueueChangeFlushed);
        }
        self.writer.clear_recording_wait(log_key);
        state.pause_owed = None;
        if state.stop_fence.is_none() {
            state.after_stop = AfterStop::Pause;
        }
        released
    }

    /// Runs the waiting entry `named`, or the first queued one, when the session is idle, no
    /// stop is unsettled and recording is current (R66, R68, D41). Entries that may not run
    /// stay waiting; an entry whose sender may no longer drive is refused (R70).
    pub(crate) async fn dispatch_named(
        &self,
        state: &mut OwnerState,
        log_key: &SessionLogKey,
        named: Option<&str>,
    ) {
        self.writer.clear_recording_wait(log_key);
        if state.pause_owed.is_some() && !self.flush_owed_pause(state, log_key).await {
            return;
        }
        let mut retrying = false;
        loop {
            if state.stop_fence.is_some() {
                return;
            }
            if self.writer.recording_health(log_key).is_behind() {
                // Register before rechecking so a concurrent recovery cannot be lost.
                self.writer.wait_for_recording(log_key);
                if self.writer.recording_health(log_key).is_behind() {
                    return;
                }
                self.writer.clear_recording_wait(log_key);
            }
            let live = self.agent.live_state(log_key).await;
            if live.as_ref().is_none_or(|live| !live.loaded) {
                state.pause_owed = Some(QueuePauseReason::AgentUnavailable);
                self.flush_owed_pause(state, log_key).await;
                return;
            }
            if live.is_some_and(|live| live.running_turn().is_some()) {
                return;
            }
            let Ok(waiting) = self.writer.waiting_prompts(log_key).await else {
                self.writer.wait_for_recording(log_key);
                return;
            };
            let next = waiting.entries.into_iter().find(|entry| {
                entry.state == WaitingState::Queued
                    && named.is_none_or(|named| entry.request_id.as_str() == named)
            });
            let Some(entry) = next else { return };
            let request_id = entry.request_id.to_string();
            // R70 at effect: the fence admitted in this run, or, for a prompt admitted in an
            // earlier run (D35), its kept authority under the feed session ready now.
            let fence = match state.queued_fences.get(&request_id) {
                Some(fence) => fence.clone(),
                None => {
                    let Some(fence) = restored_fence(&entry.authority, self.gate.ready_epoch())
                    else {
                        // Central cannot be asked: the list pauses and nothing is sent.
                        state.pause_owed = Some(QueuePauseReason::AuthorityUnavailable);
                        self.flush_owed_pause(state, log_key).await;
                        return;
                    };
                    fence
                }
            };
            let Ok(sender) = self
                .writer
                .receipt(log_key, &request_id)
                .await
                .map(|receipt| receipt.map(|receipt| receipt.sender_person_id))
            else {
                self.writer.wait_for_recording(log_key);
                return;
            };
            let Some(sender) = sender.and_then(|sender| sender.parse().ok()) else {
                return;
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
                        order: entry.order,
                        version: entry.version,
                        retrying,
                    },
                    fence: Some(fence),
                })
                .await;
            match QueuedDelivery::from(delivered) {
                // The turn may have ended, or the log caught up, before the hand-back was
                // saved, and then nothing wakes this queue again. The top of the loop looks
                // at both anew: it waits if one still holds, else tries this entry once more.
                QueuedDelivery::HandedBack { paused: None } => retrying = true,
                QueuedDelivery::HandedBack {
                    paused: Some(reason),
                } => {
                    // The next feed session must check the entry's kept authority afresh.
                    if reason == QueuePauseReason::AuthorityUnavailable {
                        state.queued_fences.remove(&request_id);
                    }
                    return;
                }
                QueuedDelivery::RefusalSaved => {
                    state.queued_fences.remove(&request_id);
                    self.release_bodies(&entry.prompt.parts).await;
                    retrying = false;
                }
                QueuedDelivery::NotRecorded(reason) => {
                    self.writer.wait_for_recording(log_key);
                    // A saved claim already prevents replay. Before a claim, the
                    // same waiting entry needs both its body and original fence.
                    tracing::warn!(
                        ?reason,
                        "queued prompt outcome not saved; stopping dispatch"
                    );
                    return;
                }
                QueuedDelivery::PauseForAuthority => {
                    state.pause_owed = Some(QueuePauseReason::AuthorityUnavailable);
                    self.flush_owed_pause(state, log_key).await;
                    if state.pause_owed.is_none() {
                        state.queued_fences.remove(&request_id);
                    }
                    return;
                }
                QueuedDelivery::Claimed => {
                    state.queued_fences.remove(&request_id);
                    return;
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
