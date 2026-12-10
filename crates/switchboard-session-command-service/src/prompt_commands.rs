//! The three prompt verbs and the queue (R64, R65, R66, R73, R74, D36): an explicit start acts
//! only on the idle state it names, an explicit steer only into the named running turn, and
//! `auto` on whatever is current; none is queued unless asked, and none starts a turn while a
//! stop is unsettled (R68) or while recording is behind (D41).

use std::num::NonZeroU32;

use switchboard_session_calls::{CommandEnding, ExpectedIdleState};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, ReceiptAction,
    WaitingState,
};
use switchboard_session_payloads::{CommandRefusalCode, Sha256Hex};

use crate::command_core::{Admitted, CommandCore, OwnerState};
use crate::command_ports::{AgentLiveState, RestoreOutcome};
use crate::command_steps::CommandStep;
use crate::prompt_delivery::{Delivered, Delivery, command};

/// What the sender asked a prompt to do.
pub(crate) enum PromptAsk {
    Auto,
    Start(ExpectedIdleState),
    Steer(switchboard_session_payloads::TurnId),
    Queue,
}

/// A new prompt, admitted and checked for order, about to be decided.
pub(crate) struct NewPrompt {
    pub(crate) request_id: String,
    pub(crate) digest: Sha256Hex,
    pub(crate) ask: PromptAsk,
    pub(crate) parts: Vec<AdmittedPart>,
    pub(crate) model: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) display_alias: Option<String>,
    pub(crate) sender_sequence: Option<u64>,
    pub(crate) expires_at_ms: u64,
    pub(crate) encoded_bytes: usize,
}

impl CommandCore {
    /// Decides a new prompt under its session's owner.
    pub(crate) async fn decide_prompt(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        prompt: NewPrompt,
    ) -> CommandEnding {
        let refuse = |reason| self.refuse(admitted, &prompt.request_id, &prompt.digest, reason);
        let live = self.agent.live_state(&admitted.log_key).await;
        let running = live.as_ref().and_then(|live| live.running_turn.clone());
        let can_steer = live.as_ref().is_some_and(|live| live.capabilities.steer);
        let is_running = running.is_some();
        let verb = match &prompt.ask {
            PromptAsk::Auto => match running {
                Some(turn_id) if can_steer => PromptVerb::Steer {
                    turn_id,
                    auto: true,
                },
                Some(_) => return refuse(CommandRefusalCode::SteerUnsupported).await,
                None => PromptVerb::Start { auto: true },
            },
            PromptAsk::Start(expected) => {
                if let Some(reason) = self.start_refusal(admitted, expected, running.as_ref()) {
                    return refuse(reason).await;
                }
                PromptVerb::Start { auto: false }
            }
            PromptAsk::Steer(target) => match running {
                None => return refuse(CommandRefusalCode::NoRunningTurn).await,
                Some(running) if running != *target => {
                    return refuse(CommandRefusalCode::TurnEnded).await;
                }
                Some(_) if !can_steer => return refuse(CommandRefusalCode::SteerUnsupported).await,
                Some(turn_id) => PromptVerb::Steer {
                    turn_id,
                    auto: false,
                },
            },
            PromptAsk::Queue => PromptVerb::Queue,
        };
        // R68: no next turn starts, and nothing goes into the stopped turn, until the stop
        // settles.
        if state.stop_fence.is_some() && !matches!(verb, PromptVerb::Queue) {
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
                .queue_or_start(state, admitted, &prompt, receipt, is_running)
                .await;
        }
        if matches!(verb, PromptVerb::Start { .. })
            && let Some(reason) = self.restore_if_unloaded(admitted, live.as_ref()).await
        {
            return refuse(reason).await;
        }
        match self
            .deliver(Delivery {
                log_key: admitted.log_key.clone(),
                request_id: prompt.request_id.clone(),
                sender: admitted.person.clone(),
                prompt: admitted_prompt,
                receipt: Some(receipt),
                fence: Some(admitted.fence.clone()),
            })
            .await
        {
            Delivered::Answered(ending) => ending,
            Delivered::Paused => {
                crate::refusals::unrecorded(CommandRefusalCode::PermissionWithdrawn)
            }
        }
    }

    /// R64: why an explicit start may not act, if it may not.
    fn start_refusal(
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
        let unchanged = admitted.head.history_id.as_str() == expected.history_id.as_str()
            && admitted.head.newest_event_number == expected.last_event_number;
        (!unchanged).then_some(CommandRefusalCode::SessionStateChanged)
    }

    /// R64: an idle saved session that is not loaded is restored for the prompt; when the exact
    /// history cannot be restored the prompt is refused before it is sent.
    async fn restore_if_unloaded(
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
        running: bool,
    ) -> CommandEnding {
        let waiting = match self.writer.waiting_prompts(&admitted.log_key).await {
            Ok(waiting) => waiting,
            Err(_) => return crate::refusals::unrecorded(CommandRefusalCode::RecordingBehind),
        };
        let parked = waiting
            .iter()
            .any(|entry| entry.state == WaitingState::Paused);
        let idle_now = !running && waiting.is_empty() && state.stop_fence.is_none();
        if idle_now {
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
                return crate::refusals::unrecorded(CommandRefusalCode::ContentUnsupported);
            };
            let admitted_prompt = admitted_prompt.clone();
            return match self
                .deliver(Delivery {
                    log_key: admitted.log_key.clone(),
                    request_id: prompt.request_id.clone(),
                    sender: admitted.person.clone(),
                    prompt: admitted_prompt,
                    receipt: Some(started),
                    fence: Some(admitted.fence.clone()),
                })
                .await
            {
                Delivered::Answered(ending) => ending,
                Delivered::Paused => {
                    crate::refusals::unrecorded(CommandRefusalCode::PermissionWithdrawn)
                }
            };
        }
        let waiting_bytes: usize = waiting
            .iter()
            .map(|entry| entry_bytes(&entry.prompt.parts))
            .sum();
        if waiting.len() >= self.limits.max_waiting_entries
            || waiting_bytes.saturating_add(prompt.encoded_bytes) > self.limits.max_waiting_bytes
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
            Err(_) => return crate::refusals::unrecorded(CommandRefusalCode::RecordingBehind),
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
                })],
            )
            .await;
        let Ok(numbers) = saved else {
            return crate::refusals::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        self.step(CommandStep::ReceiptFlushed);
        state
            .queued_fences
            .insert(prompt.request_id.clone(), admitted.fence.clone());
        CommandEnding::Queued {
            event_number: numbers.last().copied().unwrap_or_default(),
            order: NonZeroU32::new(order).unwrap_or(NonZeroU32::MIN),
            version: NonZeroU32::MIN,
        }
    }
}

/// The encoded bytes a waiting prompt holds in the waiting list.
pub(crate) fn entry_bytes(parts: &[AdmittedPart]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Text { text } => text.len(),
            AdmittedPart::ByReference { preview, .. } => preview.len(),
        })
        .sum()
}
