//! The three prompt verbs and the queue (R64, R65, R66, R73, R74, D36): an explicit start acts
//! only on the idle state it names, an explicit steer only into the named running turn, and
//! `auto` on whatever is current; none is queued unless asked, and none starts a turn while a
//! stop is unsettled (R68) or while recording is behind (D41).

use crate::owner_state_machine::GateEvent;
use std::num::NonZeroU32;

use switchboard_session_calls::{CommandEnding, ExpectedIdleState};
use switchboard_session_log::{
    AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, ReceiptAction, WaitingState,
};
use switchboard_session_payloads::CommandRefusalCode;

use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_ports::{AgentLiveState, RestoreOutcome};
use crate::command_steps::CommandStep;
use crate::command_values::{
    Delivered, Delivery, DeliveryOrigin, NewPrompt, PromptAsk, command, entry_bytes,
};
use crate::queued_authority::queued_authority;

impl CommandCore {
    /// Decides a new prompt under its session's owner.
    pub(crate) async fn decide_prompt(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        prompt: NewPrompt,
    ) -> CommandEnding {
        let refuse = |reason| self.refuse(admitted, &prompt.request_id, &prompt.digest, reason);
        if !self
            .observe_closures(state, &admitted.log_key, prompt.closed_count)
            .await
        {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        }
        let live = self.agent.live_state(&admitted.log_key).await;
        let running = live.as_ref().and_then(|live| live.running_turn().cloned());
        let can_steer = live
            .as_ref()
            .and_then(|live| live.capabilities.as_ref())
            .is_some_and(|known| known.steer);
        let switching = self.switch_held(&admitted.log_key).await;
        let verb = if switching {
            PromptVerb::Queue
        } else {
            match &prompt.ask {
                PromptAsk::Auto => match running {
                    Some(turn_id) if can_steer => PromptVerb::Steer {
                        turn_id,
                        auto: true,
                    },
                    Some(_) => return refuse(CommandRefusalCode::SteerUnsupported).await,
                    None => PromptVerb::Start { auto: true },
                },
                PromptAsk::Start(expected) => {
                    if let Some(reason) = self
                        .start_refusal(admitted, expected, running.as_ref())
                        .await
                    {
                        return refuse(reason).await;
                    }
                    PromptVerb::Start { auto: false }
                }
                PromptAsk::Steer(target) => match running {
                    None => return refuse(CommandRefusalCode::NoRunningTurn).await,
                    Some(running) if running != *target => {
                        return refuse(CommandRefusalCode::TurnEnded).await;
                    }
                    Some(_) if !can_steer => {
                        return refuse(CommandRefusalCode::SteerUnsupported).await;
                    }
                    Some(turn_id) => PromptVerb::Steer {
                        turn_id,
                        auto: false,
                    },
                },
                PromptAsk::Queue => PromptVerb::Queue,
            }
        };
        // R68: no next turn starts, and nothing goes into the stopped turn, until the stop
        // settles.
        if state.gate.stop_fence.is_some() && !matches!(verb, PromptVerb::Queue) {
            return refuse(CommandRefusalCode::StopNotSettled).await;
        }
        let admitted_prompt = AdmittedPrompt {
            verb: verb.clone(),
            model: prompt.model.clone(),
            mode: prompt.mode.clone(),
            parts: prompt.parts.clone(),
            display_alias: prompt.display_alias.clone(),
            sender_sequence: prompt.sender_sequence,
            expires_at_ms: prompt.expires_at_ms,
        };
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: prompt.digest.clone(),
            action: ReceiptAction::Prompt {
                prompt: admitted_prompt.clone(),
            },
        };
        if matches!(verb, PromptVerb::Queue) {
            return self
                .queue_or_start(state, admitted, &prompt, receipt, live.as_ref())
                .await;
        }
        let after_stop = if matches!(verb, PromptVerb::Start { .. }) {
            let unloaded = !live.as_ref().is_some_and(|live| live.loaded);
            if let Some(reason) = self.restore_if_unloaded(admitted, live.as_ref()).await {
                return refuse(reason).await;
            }
            // R64: a restore can change the session; an explicit start is checked again
            // against the state it named before anything is sent.
            if unloaded && let PromptAsk::Start(expected) = &prompt.ask {
                let running_now = self
                    .agent
                    .live_state(&admitted.log_key)
                    .await
                    .and_then(|live| live.running_turn().cloned());
                if let Some(reason) = self
                    .start_refusal(admitted, expected, running_now.as_ref())
                    .await
                {
                    return refuse(reason).await;
                }
            }
            self.settle_before_start(state, &admitted.log_key, live.as_ref())
                .await
        } else {
            false
        };
        match self
            .deliver(Delivery {
                log_key: admitted.log_key.clone(),
                request_id: prompt.request_id.clone(),
                sender: admitted.person.clone(),
                prompt: admitted_prompt,
                origin: DeliveryOrigin::Immediate(&receipt, &admitted.fence),
            })
            .await
        {
            Delivered::Answered(ending) => {
                if after_stop && let CommandEnding::Started { turn_id, .. } = &ending {
                    state.advance_gate(GateEvent::ObserveTurnStarted(Some(turn_id.clone())));
                }
                ending
            }
            Delivered::AgentUnavailable => {
                crate::command_values::unrecorded(CommandRefusalCode::HistoryNotRestored)
            }
            Delivered::TextUnreadable | Delivered::HandBackOwed(_) => {
                crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind)
            }
            Delivered::HandedBack { reason, .. } => crate::command_values::unrecorded(reason),
            Delivered::Hold { .. } | Delivered::PauseForAuthority { .. } => {
                crate::command_values::unrecorded(CommandRefusalCode::PermissionWithdrawn)
            }
        }
    }

    /// R64: why an explicit start may not act, if it may not. The idle state it named is
    /// compared, all of it, with the session's head and last turn read now under its owner,
    /// never with what admission saw before the command waited for the owner.
    async fn start_refusal(
        &self,
        admitted: &Admitted,
        expected: &ExpectedIdleState,
        running: Option<&switchboard_session_payloads::TurnId>,
    ) -> Option<CommandRefusalCode> {
        let lifetime =
            u64::try_from(self.limits.idle_state_lifetime.as_millis()).unwrap_or(u64::MAX);
        if expected.issued_at_ms.saturating_add(lifetime) < self.now_ms() {
            return Some(CommandRefusalCode::StateExpired);
        }
        if running.is_some() {
            return Some(CommandRefusalCode::TurnRunning);
        }
        let Ok(Some((head, last_turn))) = self.writer.current_idle_head(&admitted.log_key).await
        else {
            return Some(CommandRefusalCode::RecordingBehind);
        };
        let unchanged = head.history_id.as_str() == expected.history_id.as_str()
            && head.newest_event_number == expected.last_event_number
            && last_turn.as_ref().map(|turn| turn.as_str())
                == expected.last_turn_id.as_ref().map(|turn| turn.as_str());
        (!unchanged).then_some(CommandRefusalCode::SessionStateChanged)
    }

    /// R64: an idle saved session that is not loaded is restored for the prompt; when the exact
    /// history cannot be restored the prompt is refused before it is sent.
    pub(crate) async fn restore_if_unloaded(
        &self,
        admitted: &Admitted,
        live: Option<&AgentLiveState>,
    ) -> Option<CommandRefusalCode> {
        if live.is_some_and(|live| live.loaded) {
            return None;
        }
        match self.agent.restore_session(&admitted.log_key).await {
            RestoreOutcome::Restored => None,
            RestoreOutcome::NotExact | RestoreOutcome::Lost => {
                Some(CommandRefusalCode::HistoryNotRestored)
            }
        }
    }

    /// R66: a queued prompt starts at once on an idle session with nothing paused and
    /// recording current; otherwise it is saved in the waiting list, its receipt and its entry
    /// in one flush, before it is acknowledged.
    async fn queue_or_start(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        prompt: &NewPrompt,
        receipt: CommandReceipt,
        live: Option<&AgentLiveState>,
    ) -> CommandEnding {
        let waiting = match self.writer.waiting_prompts(&admitted.log_key).await {
            Ok(waiting) => waiting,
            Err(_) => {
                return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
            }
        };
        // A row that cannot be read never runs and nobody can take it away, so it must not
        // hold up a new prompt. It still counts towards the bounds below.
        if waiting.entries.is_empty() {
            state.advance_gate(GateEvent::SetPause(None));
        }
        let follows_new_start = state.gate.stop_fence.is_none()
            && live
                .and_then(AgentLiveState::running_turn)
                .is_some_and(|turn| state.gate.started_after_stop.as_ref() == Some(turn));
        let parked = !follows_new_start
            && (state.gate.pause_owed.is_some()
                || waiting
                    .entries
                    .iter()
                    .any(|entry| entry.state == WaitingState::Paused && !entry.cannot_be_sent()));
        let switching = self.switch_held(&admitted.log_key).await;
        let idle_now = !switching
            && live.is_none_or(|live| live.running_turn().is_none())
            && waiting
                .entries
                .iter()
                .all(switchboard_session_log::WaitingEntry::cannot_be_sent)
            && waiting.entry_count() < self.limits.max_waiting_entries
            && state.pending_hold.is_none()
            && state.gate.stop_fence.is_none();
        if idle_now {
            if let Some(reason) = self.restore_if_unloaded(admitted, live).await {
                return self
                    .refuse(admitted, &prompt.request_id, &prompt.digest, reason)
                    .await;
            }
            let mut started = receipt.clone();
            if let ReceiptAction::Prompt {
                prompt: admitted_prompt,
            } = &mut started.action
            {
                admitted_prompt.verb = PromptVerb::Start { auto: false };
            }
            let ReceiptAction::Prompt {
                prompt: admitted_prompt,
            } = &started.action
            else {
                return crate::command_values::unrecorded(CommandRefusalCode::ContentUnsupported);
            };
            let admitted_prompt = admitted_prompt.clone();
            let result = self
                .deliver(Delivery {
                    log_key: admitted.log_key.clone(),
                    request_id: prompt.request_id.clone(),
                    sender: admitted.person.clone(),
                    prompt: admitted_prompt,
                    origin: DeliveryOrigin::Immediate(&started, &admitted.fence),
                })
                .await;
            if matches!(
                result,
                Delivered::Answered(
                    CommandEnding::Started { .. } | CommandEnding::MayHaveHappened { .. }
                )
            ) {
                state.advance_gate(GateEvent::AcceptRelease(live.cloned()));
            }
            return match result {
                Delivered::Answered(ending) => ending,
                Delivered::AgentUnavailable => {
                    crate::command_values::unrecorded(CommandRefusalCode::HistoryNotRestored)
                }
                Delivered::TextUnreadable | Delivered::HandBackOwed(_) => {
                    crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind)
                }
                Delivered::HandedBack { reason, .. } => crate::command_values::unrecorded(reason),
                Delivered::Hold { .. } | Delivered::PauseForAuthority { .. } => {
                    crate::command_values::unrecorded(CommandRefusalCode::PermissionWithdrawn)
                }
            };
        }
        let waiting_bytes = waiting
            .entries
            .iter()
            .map(|entry| entry_bytes(&entry.prompt.parts))
            .fold(waiting.unreadable_bytes, usize::saturating_add);
        // A20: every session's waiting entries together stay under the Router's global cap.
        // A store that cannot say how much waits admits nothing (fails closed).
        let Ok(total_waiting_bytes) = self.writer.total_waiting_bytes().await else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        if waiting.entry_count() >= self.limits.max_waiting_entries
            || waiting_bytes.saturating_add(prompt.encoded_bytes) > self.limits.max_waiting_bytes
            || total_waiting_bytes.saturating_add(prompt.encoded_bytes)
                > self.limits.max_waiting_bytes_global
        {
            return self
                .refuse(
                    admitted,
                    &prompt.request_id,
                    &prompt.digest,
                    CommandRefusalCode::QueueFull,
                )
                .await;
        }
        let order = match self.writer.next_queue_order(&admitted.log_key).await {
            Ok(order) => order,
            Err(_) => {
                return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
            }
        };
        let entry_state = if parked {
            WaitingState::Paused
        } else {
            WaitingState::Queued
        };
        let saved = self
            .save(
                &admitted.log_key,
                &prompt.request_id,
                vec![command(CommandEvent::Queued {
                    receipt,
                    queue_order: order,
                    state: entry_state,
                    waiting_reason: parked
                        .then_some(switchboard_session_payloads::WaitingReason::BehindHeld),
                    authority: queued_authority(&admitted.fence),
                })],
            )
            .await;
        let Ok(numbers) = saved else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        self.agent.ensure_turn_end_watch(&admitted.log_key);
        if waiting.entries.is_empty() {
            state.advance_gate(GateEvent::RecordClosedCount(prompt.closed_count));
        }
        self.step(CommandStep::ReceiptFlushed);
        if !parked {
            let reason = if switching {
                Some(switchboard_session_payloads::WaitingReason::AccountSwitching)
            } else if state.gate.stop_fence.is_some()
                || live.is_some_and(|s| s.stopping_turn().is_some())
            {
                Some(switchboard_session_payloads::WaitingReason::StopSettling)
            } else if live.is_some_and(|s| s.running_turn().is_some()) {
                Some(switchboard_session_payloads::WaitingReason::TurnRunning)
            } else {
                None
            };
            if reason.is_some() {
                self.report_wait(&admitted.log_key, reason);
            }
        }
        // If the earlier pause is still owed, its eventual queue-wide save
        // must release this later arrival in the same transaction.
        if follows_new_start
            && state.gate.pause_owed
                == Some(switchboard_session_log::QueuePauseReason::UserInterrupt)
        {
            state.advance_gate(GateEvent::RememberRelease(
                prompt.request_id.clone(),
                prompt.request_id.clone(),
            ));
        }
        CommandEnding::Queued {
            event_number: numbers.last().copied().unwrap_or_default(),
            order: NonZeroU32::new(order).unwrap_or(NonZeroU32::MIN),
            version: NonZeroU32::MIN,
        }
    }
}
