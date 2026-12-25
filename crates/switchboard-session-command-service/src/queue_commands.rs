//! Changes that name a waiting entry and its version (R67), resuming the queue, and running the
//! next waiting prompt when a turn ends (R66, D37, D41, R70).

use switchboard_session_calls::{CommandEnding, QueueChange};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, PromptVerb, QueueChangeKind, QueuePauseReason,
    ReceiptAction, SessionLogKey, WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, Sha256Hex, TurnId};

use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_steps::CommandStep;
use crate::command_values::{Delivered, Delivery, EntryChange, command};
use crate::queued_authority::restored_fence;
use crate::saved_answer::composer_parts;

enum QueuedDelivery {
    RefusalSaved,
    NotRecorded(CommandRefusalCode),
    Claimed,
    PauseForAuthority,
}

impl From<Delivered> for QueuedDelivery {
    fn from(delivered: Delivered) -> Self {
        match delivered {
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
        let Some(entry) = waiting.iter().find(|entry| entry.request_id == *target) else {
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
        if state.stop_fence.as_ref() == Some(turn_id) {
            state.stop_fence = None;
            state.pause_owed = Some(QueuePauseReason::UserInterrupt);
            self.flush_owed_pause(state, log_key).await;
            return;
        }
        self.dispatch_named(state, log_key, None).await;
    }

    /// Set the obligation before awaiting either store call. Restart recovery
    /// independently parks every waiting entry before commands are served.
    async fn flush_owed_pause(&self, state: &mut OwnerState, log_key: &SessionLogKey) {
        let Some(reason) = state.pause_owed else {
            return;
        };
        let Ok(waiting) = self.writer.waiting_prompts(log_key).await else {
            tracing::warn!(?reason, "cannot read waiting prompts to pause them");
            return;
        };
        if waiting
            .iter()
            .any(|entry| entry.state == WaitingState::Queued)
        {
            if self
                .save(
                    log_key,
                    "",
                    vec![command(CommandEvent::QueuePaused { reason })],
                )
                .await
                .is_err()
            {
                tracing::warn!(
                    ?reason,
                    "queue pause not saved; automatic delivery remains blocked"
                );
                return;
            }
            self.step(CommandStep::QueueChangeFlushed);
        }
        state.pause_owed = None;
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
        if state.pause_owed.is_some() {
            self.flush_owed_pause(state, log_key).await;
            return;
        }
        loop {
            if state.stop_fence.is_some() || self.writer.recording_health(log_key).is_behind() {
                return;
            }
            let live = self.agent.live_state(log_key).await;
            if live.as_ref().is_none_or(|live| live.running_turn.is_some()) {
                return;
            }
            let Ok(waiting) = self.writer.waiting_prompts(log_key).await else {
                return;
            };
            let next = waiting.into_iter().find(|entry| {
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
                    receipt: None,
                    fence: Some(fence),
                })
                .await;
            match QueuedDelivery::from(delivered) {
                QueuedDelivery::RefusalSaved => {
                    state.queued_fences.remove(&request_id);
                    self.release_bodies(&entry.prompt.parts).await;
                }
                QueuedDelivery::NotRecorded(reason) => {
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
