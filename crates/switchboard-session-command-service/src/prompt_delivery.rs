//! Handing a prompt to the agent (R61, R65, R70, R71, R79): check who may drive again, verify
//! every body kept by reference, flush the claim and the turn's admission identity, call the
//! agent outside any save, then flush the placement and the user message in one save.

use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobRead, CommandEndOutcome, CommandEvent, PromptVerb,
    QueuePauseReason, SessionLogEventPayload, SessionLogKey,
};
use switchboard_session_payloads::{
    CommandRefusalCode, FirstSeenAtMs, Item, ItemBody, ItemId, Sha256Hex, UserBody,
};

use crate::agent_output_correlation::{AnsweringOutput, steered_into};
use crate::command_core::{CommandCore, EffectCheck};
use crate::command_ports::{AgentPrompt, HubPlacement, PlacementOutcome, PromptUserMessage};
use crate::command_steps::CommandStep;
use crate::command_values::{
    Delivered, Delivery, DeliveryOrigin, SteerAnswer, command, command_sender, message_text,
    next_move, refused_event, unrecorded,
};
use crate::content_digest::sha256_hex;

impl CommandCore {
    pub(crate) async fn deliver(&self, delivery: Delivery<'_>) -> Delivered {
        let request_id = delivery.request_id.as_str();
        let immediate = matches!(delivery.origin, DeliveryOrigin::Immediate(_));
        let digest = match delivery.origin {
            DeliveryOrigin::Immediate(receipt) => receipt.content_sha256.clone(),
            DeliveryOrigin::Waiting { .. } => sha256_hex(request_id.as_bytes()),
        };
        // Check 2 (R70): who may drive, again, before any effect.
        if let Some(stopped) = self.stop_unless_effect_allowed(&delivery, &digest).await {
            return stopped;
        }
        // R79: every body kept by reference is read whole and checked before anything acts.
        let text = match self.whole_text(&delivery.log_key, &delivery.prompt).await {
            Ok(text) => text,
            // The queue owns the only copy. Retry a failed read before claiming it.
            Err(reason @ CommandRefusalCode::RecordingBehind) if !immediate => {
                return Delivered::Answered(unrecorded(reason));
            }
            Err(reason) => {
                let mut events = Vec::new();
                if let DeliveryOrigin::Immediate(receipt) = delivery.origin {
                    events.push(command(CommandEvent::Received {
                        receipt: receipt.clone(),
                    }));
                }
                events.push(command(CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                }));
                let saved = self.save(&delivery.log_key, request_id, events).await;
                return Delivered::Answered(CommandEnding::Refused {
                    reason,
                    next: next_move(reason),
                    event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                    expected_sequence: None,
                });
            }
        };
        self.step(CommandStep::PromptBodyRead);
        // Check 2 once more: the body read may have outlasted the sender's permission, so it is
        // checked right before the claim is saved and the agent is called.
        if let Some(stopped) = self.stop_unless_effect_allowed(&delivery, &digest).await {
            return stopped;
        }
        let turn_id = match &delivery.prompt.verb {
            PromptVerb::Steer { turn_id, .. } => turn_id.clone(),
            PromptVerb::Start { .. } | PromptVerb::Queue => match self.mint().parse() {
                Ok(turn_id) => turn_id,
                Err(_) => {
                    return Delivered::Answered(unrecorded(CommandRefusalCode::ContentUnsupported));
                }
            },
        };
        let Ok(item_id) = self.mint().parse::<ItemId>() else {
            return Delivered::Answered(unrecorded(CommandRefusalCode::ContentUnsupported));
        };
        // R61: the claim and the turn's admission identity are flushed before the agent hears
        // of the prompt; a prompt that acts at once flushes its receipt in the same save.
        let mut claim = Vec::new();
        if let DeliveryOrigin::Immediate(receipt) = delivery.origin {
            claim.push(command(CommandEvent::Received {
                receipt: receipt.clone(),
            }));
        }
        claim.push(command(CommandEvent::Claimed {
            turn_id: Some(turn_id.clone()),
            admission_id: self.mint(),
        }));
        let claim_number = match self.save(&delivery.log_key, request_id, claim).await {
            Ok(numbers) => numbers.last().copied().unwrap_or_default(),
            Err(_) => {
                return Delivered::Answered(if immediate {
                    unrecorded(CommandRefusalCode::RecordingBehind)
                } else {
                    CommandEnding::Refused {
                        reason: CommandRefusalCode::RecordingBehind,
                        next: next_move(CommandRefusalCode::RecordingBehind),
                        event_number: None,
                        expected_sequence: None,
                    }
                });
            }
        };
        if immediate {
            self.step(CommandStep::ReceiptFlushed);
        }
        self.step(CommandStep::ClaimFlushed);
        // Authority can change while saving. Loss of contact leaves a waiting
        // prompt eligible for a later check. A withdrawal ends it.
        let check = delivery
            .fence
            .as_ref()
            .map_or(EffectCheck::Withdrawn, |fence| self.effect_allowed(fence));
        if check == EffectCheck::AuthorityUnavailable
            && let DeliveryOrigin::Waiting { order, version, .. } = delivery.origin
        {
            return self
                .hand_back(
                    &delivery,
                    order,
                    version,
                    CommandRefusalCode::SessionStateChanged,
                    Some(QueuePauseReason::AuthorityUnavailable),
                )
                .await;
        }
        if check != EffectCheck::Allowed {
            let reason = CommandRefusalCode::PermissionWithdrawn;
            let saved = self
                .save(
                    &delivery.log_key,
                    request_id,
                    vec![command(CommandEvent::Ended {
                        outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                    })],
                )
                .await;
            return Delivered::Answered(CommandEnding::Refused {
                reason,
                next: next_move(reason),
                event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                expected_sequence: None,
            });
        }
        let Ok(request) = request_id.parse() else {
            return Delivered::Answered(CommandEnding::MayHaveHappened {
                event_number: claim_number,
            });
        };
        let Ok(first_seen_at_ms) = FirstSeenAtMs::try_from(self.now_ms()) else {
            return Delivered::Answered(CommandEnding::MayHaveHappened {
                event_number: claim_number,
            });
        };
        let (message_text, body_ref) = message_text(&delivery.prompt.parts, &text);
        let agent_prompt = AgentPrompt {
            request_id: request,
            item_id: item_id.clone(),
            text,
            model: delivery.prompt.model.clone(),
            mode: delivery.prompt.mode.clone(),
            sender: command_sender(&delivery),
            user_message: PromptUserMessage {
                text: message_text,
                sender: delivery.sender.to_string(),
                display_alias: delivery
                    .prompt
                    .display_alias
                    .as_deref()
                    .map(switchboard_session_payloads::bounded_display_alias),
                body_ref,
                first_seen_at_ms,
            },
        };
        let steer = matches!(delivery.prompt.verb, PromptVerb::Steer { .. });
        let outcome = if steer {
            self.agent
                .steer_turn(&delivery.log_key, &turn_id, &agent_prompt)
                .await
        } else {
            self.agent
                .start_turn(&delivery.log_key, &turn_id, &agent_prompt)
                .await
        };
        self.step(CommandStep::AgentAnswered);
        if let PlacementOutcome::NotNow(reason) = outcome
            && let DeliveryOrigin::Waiting {
                order,
                version,
                retrying,
            } = delivery.origin
        {
            let pause = if !retrying
                && matches!(
                    reason,
                    CommandRefusalCode::TurnRunning | CommandRefusalCode::RecordingBehind
                ) {
                None
            } else {
                Some(QueuePauseReason::AgentUnavailable)
            };
            return self
                .hand_back(&delivery, order, version, reason, pause)
                .await;
        }
        Delivered::Answered(match outcome {
            PlacementOutcome::Placed(placed) => {
                let steered = steered_into(&delivery.prompt.verb, &placed.turn_id);
                self.place(&delivery, &agent_prompt, placed, steered)
                    .await
                    .unwrap_or(CommandEnding::MayHaveHappened {
                        event_number: claim_number,
                    })
                    .into_steer_if(steered)
            }
            PlacementOutcome::NotNow(reason) | PlacementOutcome::Refused(reason) => {
                let saved = self
                    .save(
                        &delivery.log_key,
                        request_id,
                        vec![command(CommandEvent::Ended {
                            outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                        })],
                    )
                    .await;
                CommandEnding::Refused {
                    reason,
                    next: next_move(reason),
                    event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                    expected_sequence: None,
                }
            }
            PlacementOutcome::Lost => CommandEnding::MayHaveHappened {
                event_number: claim_number,
            },
        })
    }

    async fn hand_back(
        &self,
        delivery: &Delivery<'_>,
        order: u32,
        version: u32,
        reason: CommandRefusalCode,
        pause: Option<QueuePauseReason>,
    ) -> Delivered {
        let Some(entry_version) = version.checked_add(1) else {
            return Delivered::Answered(unrecorded(reason));
        };
        let mut events = vec![command(CommandEvent::HandedBack {
            queue_order: order,
            entry_version,
            reason,
        })];
        if let Some(reason) = pause {
            if entry_version == u32::MAX {
                return Delivered::Answered(unrecorded(CommandRefusalCode::RecordingBehind));
            }
            events.push(command(CommandEvent::QueuePaused { reason }));
        }
        if self
            .save(&delivery.log_key, &delivery.request_id, events)
            .await
            .is_err()
        {
            return Delivered::Answered(unrecorded(reason));
        }
        self.step(CommandStep::QueueChangeFlushed);
        Delivered::HandedBack {
            reason,
            paused: pause,
        }
    }

    /// R71, R78: the placement and the user message, under the id, at the place and with the
    /// first sight the hub gave it and with the body fields the agent port was handed, in one
    /// forced save. Only
    /// once that is saved does the prompt await the agent's answering output, and is seen at
    /// the agent if that output already came (R62).
    async fn place(
        &self,
        delivery: &Delivery<'_>,
        prompt: &AgentPrompt,
        placed: HubPlacement,
        steered: bool,
    ) -> Option<CommandEnding> {
        let HubPlacement {
            turn_id,
            place,
            live_place,
            item_id,
            first_seen_at_ms,
        } = placed;
        // R62: a steer is answered only by output after its own message; a prompt that
        // started its turn (or that the agent started one for) by any on it.
        let answering = if steered {
            AnsweringOutput::AfterPlace(live_place.get())
        } else {
            AnsweringOutput::AnyOnTurn
        };
        let message = prompt.user_message.clone();
        let item = switchboard_session_events::item_within_limit(Item {
            id: item_id.clone(),
            turn: Some(turn_id.clone()),
            order: place,
            first_seen_at_ms,
            body: ItemBody::User {
                body: UserBody::Message {
                    text: message.text,
                    sender: message.sender,
                    display_alias: message.display_alias,
                    body_ref: message.body_ref,
                },
            },
        });
        let numbers = self
            .save(
                &delivery.log_key,
                &delivery.request_id,
                vec![
                    command(CommandEvent::Placed {
                        turn_id: turn_id.clone(),
                        item_id: item_id.clone(),
                    }),
                    SessionLogEventPayload::ItemFinished { item },
                ],
            )
            .await
            .ok()?;
        self.step(CommandStep::PlacementFlushed);
        if self.outputs.placed(
            &delivery.log_key,
            &delivery.request_id,
            &turn_id,
            &item_id,
            answering,
        ) {
            self.output_seen(&delivery.log_key, &delivery.request_id)
                .await;
        }
        Some(CommandEnding::Started {
            event_number: numbers.first().copied()?,
            turn_id,
            item_id,
        })
    }

    /// Check 2 (R70) for a delivery: `None` while its sender may still drive. Otherwise a
    /// waiting prompt pauses when Central cannot be asked, and any other prompt is refused
    /// `PermissionWithdrawn`; nothing reaches the agent.
    async fn stop_unless_effect_allowed(
        &self,
        delivery: &Delivery<'_>,
        digest: &Sha256Hex,
    ) -> Option<Delivered> {
        let immediate = matches!(delivery.origin, DeliveryOrigin::Immediate(_));
        let check = delivery
            .fence
            .as_ref()
            .map_or(EffectCheck::Withdrawn, |fence| self.effect_allowed(fence));
        match check {
            EffectCheck::Allowed => None,
            EffectCheck::AuthorityUnavailable if !immediate => Some(Delivered::PauseForAuthority),
            EffectCheck::AuthorityUnavailable | EffectCheck::Withdrawn => {
                let reason = CommandRefusalCode::PermissionWithdrawn;
                let saved = self
                    .save(
                        &delivery.log_key,
                        &delivery.request_id,
                        vec![refused_event(&delivery.sender, digest, reason)],
                    )
                    .await;
                Some(Delivered::Answered(CommandEnding::Refused {
                    reason,
                    next: next_move(reason),
                    event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                    expected_sequence: None,
                }))
            }
        }
    }

    /// The prompt's whole text, every body kept by reference read whole and verified against
    /// its reference's hash (R79).
    async fn whole_text(
        &self,
        log_key: &SessionLogKey,
        prompt: &AdmittedPrompt,
    ) -> Result<String, CommandRefusalCode> {
        let mut text = String::new();
        for part in &prompt.parts {
            match part {
                AdmittedPart::Text { text: part } => text.push_str(part),
                AdmittedPart::ByReference { body_ref, .. } => {
                    let read = self
                        .writer
                        .read_body_blob(log_key, &body_ref.blob_id, 0, None)
                        .await
                        .map_err(|_| CommandRefusalCode::RecordingBehind)?;
                    let BodyBlobRead::Bytes { bytes, .. } = read else {
                        return Err(CommandRefusalCode::BodyHashMismatch);
                    };
                    if sha256_hex(&bytes) != body_ref.sha256_hex {
                        return Err(CommandRefusalCode::BodyHashMismatch);
                    }
                    text.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
        }
        Ok(text)
    }
}
