//! Handing a prompt to the agent (R61, R65, R70, R71, R79): check who may drive again, verify
//! every body kept by reference, flush the claim and the turn's admission identity, call the
//! agent outside any save, then flush the placement and the user message in one save.

use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobRead, CommandEndOutcome, CommandEvent, PromptVerb,
    QueuePauseReason, SessionLogEventPayload, SessionLogKey,
};
use switchboard_session_payloads::{
    CommandRefusalCode, FirstSeenAtMs, Item, ItemBody, ItemId, UserBody, WaitingReason,
};
use switchboard_session_read_service::WaitingPermission;

use crate::agent_output_correlation::{AnsweringOutput, steered_into};
use crate::command_core::{CommandCore, EffectCheck};
use crate::command_ports::{AgentPrompt, HubPlacement, PlacementOutcome, PromptUserMessage};
use crate::command_steps::CommandStep;
use crate::command_values::{
    Delivered, Delivery, DeliveryOrigin, SteerAnswer, command, command_sender, message_text,
    next_move, refused_event, unrecorded,
};
use crate::content_digest::sha256_hex;

enum BodyReadFailure {
    Unavailable,
    Damaged,
}

enum UnsentWait {
    Hold(WaitingReason),
    Return(Option<QueuePauseReason>),
}

fn waiting_refusal(code: CommandRefusalCode, repeated: bool) -> UnsentWait {
    use CommandRefusalCode as Code;
    use UnsentWait::{Hold, Return};
    match code {
        Code::TurnRunning | Code::SessionStateChanged | Code::RecordingBehind if !repeated => {
            Return(None)
        }
        Code::SessionArchived | Code::SessionEnded => Return(None),
        Code::SessionClosed => Return(Some(QueuePauseReason::SessionClosed)),
        Code::TurnRunning
        | Code::SessionStateChanged
        | Code::RecordingBehind
        | Code::HistoryNotRestored => Return(Some(QueuePauseReason::AgentUnavailable)),
        Code::PermissionWithdrawn => Hold(WaitingReason::SenderMayNotDrive),
        Code::BodyHashMismatch => Hold(WaitingReason::TextDamaged),
        Code::ContentUnsupported => Hold(WaitingReason::ContentUnsupported),
        Code::RequestIdConflict
        | Code::RequestRetired
        | Code::RequestExpired
        | Code::OutOfOrder
        | Code::StateExpired
        | Code::NoRunningTurn
        | Code::TurnEnded
        | Code::SteerUnsupported
        | Code::QueueFull
        | Code::VersionMismatch
        | Code::TurnAlreadyEnded
        | Code::StopNotSettled
        | Code::ForkUnsupported
        | Code::CompactUnsupported
        | Code::ForkUnavailable
        | Code::ForkRefused
        | Code::RewindUnsupported
        | Code::EmptyTitle
        | Code::AgentRenameUnsupported
        | Code::PromptTooLarge
        | Code::StageRetired
        | Code::StageMismatch
        | Code::UnknownEntry => {
            tracing::warn!(?code, "unexpected refusal while starting a waiting prompt");
            Return(Some(QueuePauseReason::AgentUnavailable))
        }
    }
}

impl CommandCore {
    pub(crate) async fn deliver(&self, delivery: Delivery<'_>) -> Delivered {
        let release = matches!(delivery.origin, DeliveryOrigin::Immediate(..))
            && delivery
                .prompt
                .parts
                .iter()
                .any(|part| matches!(part, AdmittedPart::Attachment { .. }));
        let outcome = self.handover(&delivery).await;
        // Normal placement and refusal already release in their save. Lost
        // answers and failed saves have no waiting entry to own the claim.
        if release
            && !matches!(
                outcome,
                Delivered::Answered(
                    CommandEnding::Started { .. }
                        | CommandEnding::Steered { .. }
                        | CommandEnding::Refused {
                            event_number: Some(_),
                            ..
                        }
                )
            )
            && self
                .writer
                .release_immediate_files(&delivery.log_key, &delivery.request_id)
                .await
                .is_err()
        {
            tracing::warn!("immediate attachment cleanup deferred to restart");
        }
        outcome
    }

    async fn handover(&self, delivery: &Delivery<'_>) -> Delivered {
        let request_id = delivery.request_id.as_str();
        let immediate = matches!(delivery.origin, DeliveryOrigin::Immediate(..));
        // Check 2 (R70): who may drive, again, before any effect.
        if let Some(stopped) = self.stop_unless_effect_allowed(delivery, false).await {
            return stopped;
        }
        // R79: every body kept by reference is read whole and checked before anything acts.
        let text = match self.whole_text(&delivery.log_key, &delivery.prompt).await {
            Ok(text) => text,
            // The queue owns the only copy. Retry a failed read before claiming it.
            Err(BodyReadFailure::Unavailable) if !immediate => {
                return Delivered::TextUnreadable;
            }
            Err(BodyReadFailure::Damaged) if !immediate => {
                return Delivered::Hold {
                    reason: WaitingReason::TextDamaged,
                    hand_back: None,
                };
            }
            Err(failure) => {
                let reason = match failure {
                    BodyReadFailure::Unavailable => CommandRefusalCode::RecordingBehind,
                    BodyReadFailure::Damaged => CommandRefusalCode::BodyHashMismatch,
                };
                let mut events = Vec::new();
                if let DeliveryOrigin::Immediate(receipt, _) = delivery.origin {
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
        let attachments = match self.delivery_files(delivery, &text).await {
            Ok(files) => files,
            Err(CommandRefusalCode::RecordingBehind) if !immediate => {
                return Delivered::TextUnreadable;
            }
            Err(CommandRefusalCode::HistoryNotRestored) if !immediate => {
                return Delivered::AgentUnavailable;
            }
            Err(CommandRefusalCode::BodyHashMismatch) if !immediate => {
                return Delivered::Hold {
                    reason: WaitingReason::TextDamaged,
                    hand_back: None,
                };
            }
            Err(_) if !immediate => {
                return Delivered::Hold {
                    reason: WaitingReason::ContentUnsupported,
                    hand_back: None,
                };
            }
            Err(reason) => return Delivered::Answered(unrecorded(reason)),
        };
        self.step(CommandStep::PromptBodyRead);
        // Check 2 once more: the body read may have outlasted the sender's permission, so it is
        // checked right before the claim is saved and the agent is called.
        if let Some(stopped) = self.stop_unless_effect_allowed(delivery, false).await {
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
        let (request, first_seen_at_ms) = match prompt_identity(request_id, self.now_ms()) {
            Ok(identity) => identity,
            Err(reason) => return Delivered::Answered(unrecorded(reason)),
        };
        // R61: the claim and the turn's admission identity are flushed before the agent hears
        // of the prompt; a prompt that acts at once flushes its receipt in the same save.
        let mut claim = Vec::new();
        if let DeliveryOrigin::Immediate(receipt, _) = delivery.origin {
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
        // The forced save can outlast permission. Check again before handover.
        if let Some(stopped) = self.stop_unless_effect_allowed(delivery, true).await {
            return stopped;
        }
        let (message_text, body_ref) = message_text(&delivery.prompt.parts, &text);
        let agent_prompt = AgentPrompt {
            attachments,
            request_id: request,
            item_id: item_id.clone(),
            text,
            model: delivery.prompt.model.clone(),
            mode: delivery.prompt.mode.clone(),
            sender: command_sender(delivery),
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
        let outcome = if let DeliveryOrigin::Waiting {
            record_refusal: Some(reason),
            ..
        } = delivery.origin
        {
            PlacementOutcome::NotNow(reason)
        } else if steer {
            self.agent
                .steer_turn(&delivery.log_key, &turn_id, &agent_prompt)
                .await
        } else {
            self.agent
                .start_turn(&delivery.log_key, &turn_id, &agent_prompt)
                .await
        };
        self.step(CommandStep::AgentAnswered);
        if let DeliveryOrigin::Waiting {
            order,
            version,
            retried,
            ..
        } = delivery.origin
        {
            let unsent = match &outcome {
                PlacementOutcome::AgentSignInRequired => Some((
                    CommandRefusalCode::PermissionWithdrawn,
                    UnsentWait::Return(Some(QueuePauseReason::AgentUnavailable)),
                )),
                PlacementOutcome::Refused(code) | PlacementOutcome::NotNow(code) => {
                    Some((*code, waiting_refusal(*code, retried.contains(code))))
                }
                PlacementOutcome::Lost | PlacementOutcome::Placed(_) => None,
            };
            if let Some((code, wait)) = unsent {
                return match wait {
                    UnsentWait::Return(pause) => {
                        self.hand_back(delivery, order, version, code, pause).await
                    }
                    UnsentWait::Hold(reason) => Delivered::Hold {
                        reason,
                        hand_back: Some(code),
                    },
                };
            }
        }
        // The immediate command contract predates provider-specific sign-in failures.
        Delivered::Answered(match outcome {
            PlacementOutcome::Placed(placed) => {
                let steered = steered_into(&delivery.prompt.verb, &placed.turn_id);
                self.place(delivery, &agent_prompt, placed, steered)
                    .await
                    .unwrap_or(CommandEnding::MayHaveHappened {
                        event_number: claim_number,
                    })
                    .into_steer_if(steered)
            }
            PlacementOutcome::NotNow(reason) | PlacementOutcome::Refused(reason) => {
                self.refused_placement(delivery, reason).await
            }
            PlacementOutcome::AgentSignInRequired => {
                self.refused_placement(delivery, CommandRefusalCode::PermissionWithdrawn)
                    .await
            }
            PlacementOutcome::Lost => CommandEnding::MayHaveHappened {
                event_number: claim_number,
            },
        })
    }

    async fn refused_placement(
        &self,
        delivery: &Delivery<'_>,
        reason: CommandRefusalCode,
    ) -> CommandEnding {
        let saved = self
            .save(
                &delivery.log_key,
                &delivery.request_id,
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
            events.push(command(CommandEvent::QueuePaused {
                reason,
                waiting_reason: reason.waiting_reason(),
            }));
        }
        if self
            .save(&delivery.log_key, &delivery.request_id, events.clone())
            .await
            .is_err()
        {
            return Delivered::HandBackOwed(events);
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

    /// A claim and any required confirmation pause go back in the same save.
    async fn stop_unless_effect_allowed(
        &self,
        delivery: &Delivery<'_>,
        claimed: bool,
    ) -> Option<Delivered> {
        match delivery.origin {
            DeliveryOrigin::Waiting {
                authority,
                order,
                version,
                ..
            } => {
                let permission = self.gate.waiting_permission(authority);
                let retry_after = match permission {
                    WaitingPermission::Deliver => return None,
                    WaitingPermission::Unknown { ready_count } => Some(ready_count),
                    WaitingPermission::Changed => None,
                    WaitingPermission::Withdrawn => {
                        return Some(Delivered::Hold {
                            reason: WaitingReason::SenderMayNotDrive,
                            hand_back: claimed.then_some(CommandRefusalCode::PermissionWithdrawn),
                        });
                    }
                };
                tracing::warn!(
                    ?permission,
                    claimed,
                    "waiting prompt blocked by authority check"
                );
                if claimed {
                    let result = self
                        .hand_back(
                            delivery,
                            order,
                            version,
                            CommandRefusalCode::SessionStateChanged,
                            retry_after
                                .is_none()
                                .then_some(QueuePauseReason::ConfirmationNeeded),
                        )
                        .await;
                    if !matches!(result, Delivered::HandedBack { .. }) {
                        return Some(result);
                    }
                }
                Some(Delivered::PauseForAuthority {
                    saved: claimed,
                    retry_after,
                })
            }
            DeliveryOrigin::Immediate(receipt, fence) => {
                let check = self.effect_allowed(fence);
                if check == EffectCheck::Allowed {
                    return None;
                }
                tracing::warn!(
                    ?check,
                    claimed,
                    "immediate prompt refused by authority check"
                );
                let reason = CommandRefusalCode::PermissionWithdrawn;
                let event = if claimed {
                    command(CommandEvent::Ended {
                        outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                    })
                } else {
                    refused_event(&delivery.sender, &receipt.content_sha256, reason)
                };
                let saved = self
                    .save(&delivery.log_key, &delivery.request_id, vec![event])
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
    ) -> Result<String, BodyReadFailure> {
        let mut text = String::new();
        for part in &prompt.parts {
            match part {
                AdmittedPart::Attachment { .. } => {}
                AdmittedPart::Text { text: part } => text.push_str(part),
                AdmittedPart::ByReference { body_ref, .. } => {
                    let read = self
                        .writer
                        .read_body_blob(log_key, &body_ref.blob_id, 0, None)
                        .await
                        .map_err(|_| BodyReadFailure::Unavailable)?;
                    let BodyBlobRead::Bytes { bytes, .. } = read else {
                        return Err(BodyReadFailure::Damaged);
                    };
                    if sha256_hex(&bytes) != body_ref.sha256_hex {
                        return Err(BodyReadFailure::Damaged);
                    }
                    text.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
        }
        Ok(text)
    }
}

fn prompt_identity(
    request_id: &str,
    now_ms: u64,
) -> Result<(workspace_ids::RequestId, FirstSeenAtMs), CommandRefusalCode> {
    Ok((
        request_id
            .parse()
            .map_err(|_| CommandRefusalCode::ContentUnsupported)?,
        FirstSeenAtMs::try_from(now_ms).map_err(|_| CommandRefusalCode::ContentUnsupported)?,
    ))
}
#[cfg(test)]
#[path = "prompt_identity_test.rs"]
mod identity_tests;
