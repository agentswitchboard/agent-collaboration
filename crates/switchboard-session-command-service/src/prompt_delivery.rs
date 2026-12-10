//! Handing a prompt to the agent (R61, R65, R70, R71, R79): check who may drive again, verify
//! every body kept by reference, flush the claim and the turn's admission identity, call the
//! agent outside any save, then flush the placement and the user message in one save.

use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobRead, CommandEndOutcome, CommandEvent, CommandReceipt,
    PromptVerb, QueuePauseReason, SessionLogEventPayload, SessionLogKey,
};
use switchboard_session_payloads::{
    BoundedText, CommandRefusalCode, FirstSeenAtMs, Item, ItemBody, ItemId, ItemOrder, TurnId,
    UserBody,
};
use switchboard_session_read_service::ReleaseFence;
use workspace_ids::PersonId;

use crate::command_core::{CommandCore, EffectCheck};
use crate::command_ports::{AgentPrompt, PlacementOutcome};
use crate::command_steps::CommandStep;
use crate::content_digest::sha256_hex;
use crate::refusals::{next_move, refused_event, unrecorded};

/// The most text a user message's item carries before it is cut (D47: 320 KiB per item).
const ITEM_TEXT_MAX_BYTES: usize = 320 * 1024;

/// One prompt about to be handed on.
pub(crate) struct Delivery {
    pub(crate) log_key: SessionLogKey,
    pub(crate) request_id: String,
    pub(crate) sender: PersonId,
    pub(crate) prompt: AdmittedPrompt,
    /// The receipt to flush with the claim, for a prompt that acts at once; `None` for a
    /// waiting entry, whose "queued" receipt is already in the log.
    pub(crate) receipt: Option<CommandReceipt>,
    pub(crate) fence: Option<ReleaseFence>,
}

/// What came of a delivery attempt, for the owner's queue and its answer.
pub(crate) enum Delivered {
    Answered(CommandEnding),
    /// Central could not be asked: the waiting list paused; nothing was sent.
    Paused,
}

impl CommandCore {
    pub(crate) async fn deliver(&self, delivery: Delivery) -> Delivered {
        let request_id = delivery.request_id.as_str();
        let immediate = delivery.receipt.is_some();
        let digest = delivery
            .receipt
            .as_ref()
            .map(|receipt| receipt.content_sha256.clone())
            .unwrap_or_else(|| sha256_hex(request_id.as_bytes()));
        // Check 2 (R70): who may drive, again, before any effect.
        let check = delivery
            .fence
            .as_ref()
            .map_or(EffectCheck::Withdrawn, |fence| self.effect_allowed(fence));
        match check {
            EffectCheck::Allowed => {}
            EffectCheck::AuthorityUnavailable if !immediate => {
                let _ = self
                    .save(
                        &delivery.log_key,
                        "",
                        vec![command(CommandEvent::QueuePaused {
                            reason: QueuePauseReason::AuthorityUnavailable,
                        })],
                    )
                    .await;
                return Delivered::Paused;
            }
            EffectCheck::AuthorityUnavailable | EffectCheck::Withdrawn => {
                let reason = CommandRefusalCode::PermissionWithdrawn;
                let saved = self
                    .save(
                        &delivery.log_key,
                        request_id,
                        vec![refused_event(&delivery.sender, &digest, reason)],
                    )
                    .await;
                return Delivered::Answered(CommandEnding::Refused {
                    reason,
                    next: next_move(reason),
                    event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
                    expected_sequence: None,
                });
            }
        }
        // R79: every body kept by reference is read whole and checked before anything acts.
        let text = match self.whole_text(&delivery.log_key, &delivery.prompt).await {
            Ok(text) => text,
            Err(reason) => {
                let mut events = Vec::new();
                if let Some(receipt) = delivery.receipt.clone() {
                    events.push(command(CommandEvent::Received { receipt }));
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
        if let Some(receipt) = delivery.receipt.clone() {
            claim.push(command(CommandEvent::Received { receipt }));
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
        let Ok(request) = request_id.parse() else {
            return Delivered::Answered(CommandEnding::MayHaveHappened {
                event_number: claim_number,
            });
        };
        let agent_prompt = AgentPrompt {
            request_id: request,
            item_id: item_id.clone(),
            text,
            model: delivery.prompt.model.clone(),
            mode: delivery.prompt.mode.clone(),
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
        Delivered::Answered(match outcome {
            PlacementOutcome::Placed {
                turn_id: placed_turn,
                place,
            } => self
                .place(&delivery, &item_id, &placed_turn, place, claim_number)
                .await
                .unwrap_or(CommandEnding::MayHaveHappened {
                    event_number: claim_number,
                })
                .into_steer_if(steer && placed_turn == turn_id),
            PlacementOutcome::Refused(reason) => {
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

    /// R71, R78: the placement and the user message, with its place, sender, display alias
    /// and body reference, in one forced save.
    async fn place(
        &self,
        delivery: &Delivery,
        item_id: &ItemId,
        turn_id: &TurnId,
        place: ItemOrder,
        claim_number: u64,
    ) -> Option<CommandEnding> {
        let first_seen = FirstSeenAtMs::try_from(self.now_ms()).ok()?;
        let (text, body_ref) = message_text(&delivery.prompt.parts);
        let item = Item {
            id: item_id.clone(),
            turn: Some(turn_id.clone()),
            order: place,
            first_seen_at_ms: first_seen,
            body: ItemBody::User {
                body: UserBody::Message {
                    text,
                    sender: delivery.sender.to_string(),
                    display_alias: delivery.prompt.display_alias.clone(),
                    body_ref,
                },
            },
        };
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
        let _ = claim_number;
        Some(CommandEnding::Started {
            event_number: numbers.first().copied()?,
            turn_id: turn_id.clone(),
            item_id: item_id.clone(),
        })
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

/// The text a user message's item shows, and its body reference when it is kept by one.
fn message_text(
    parts: &[AdmittedPart],
) -> (
    BoundedText,
    Option<switchboard_session_payloads::LargeBodyRef>,
) {
    let mut body_ref = None;
    let mut text = String::new();
    for part in parts {
        match part {
            AdmittedPart::Text { text: part } => text.push_str(part),
            AdmittedPart::ByReference {
                body_ref: reference,
                preview,
            } => {
                text.push_str(preview);
                body_ref.get_or_insert_with(|| reference.clone());
            }
        }
    }
    if text.len() <= ITEM_TEXT_MAX_BYTES {
        return (BoundedText::whole(text), body_ref);
    }
    let mut end = ITEM_TEXT_MAX_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let full = u64::try_from(text.len()).unwrap_or(u64::MAX);
    let kept = text.get(..end).unwrap_or_default().to_owned();
    (
        BoundedText::cut(kept.clone(), full.into()).unwrap_or_else(|_| BoundedText::whole(kept)),
        body_ref,
    )
}

pub(crate) fn command(command: CommandEvent) -> SessionLogEventPayload {
    SessionLogEventPayload::Command { command }
}

trait SteerAnswer {
    fn into_steer_if(self, steered: bool) -> Self;
}

impl SteerAnswer for CommandEnding {
    /// A placement into the named running turn is a steer; anything else is reported as the
    /// new turn it really was (R65).
    fn into_steer_if(self, steered: bool) -> Self {
        match self {
            Self::Started {
                event_number,
                turn_id,
                item_id,
            } if steered => Self::Steered {
                event_number,
                turn_id,
                item_id,
            },
            other => other,
        }
    }
}
