//! Delivery evidence and deadline settlement for one Central direct message.
use super::message_effects::{NotUuidV7, queue_message};
use central_engine_model::{
    Context, EngineTime, EventTag, Machine, MachineKind, RefusalTag, StateTag, Transition,
    TransitionError,
};
use workspace_ids::{MachineId, MessageId, RequestId, SessionRef};
use workspace_model::{Timestamp, central_mail as mail};

pub struct DirectMessage;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DirectMessageSubject {
    pub(crate) id: MessageId,
    pub(crate) sender_session: Option<SessionRef>,
    pub(crate) sender_request_id: RequestId,
    pub(crate) recipient: MachineId,
    /// When Central stops offering the message, as the sender is told it.
    pub(crate) cutoff: Timestamp,
    /// When the sender is told the message still waits; `None` when that is never owed.
    pub(crate) still_waiting_mark: Option<EngineTime>,
    /// When the message settles unconfirmed.
    pub(crate) deadline_mark: EngineTime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FinalReceipt {
    Seen { completed_at: Timestamp },
    Refused { reason: mail::MessageRefusal },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DirectLifecycle {
    Queued,
    Delivered {
        arrived_at: Timestamp,
    },
    Final {
        receipt: FinalReceipt,
        arrived_at: Option<Timestamp>,
    },
}

impl DirectLifecycle {
    pub(crate) fn project_message_status(self, deadline_passed: bool) -> mail::MessageStatus {
        use mail::MessageStatus;
        match self {
            Self::Queued => MessageStatus::Sent { deadline_passed },
            Self::Delivered { arrived_at } => MessageStatus::Delivered {
                arrived_at,
                deadline_passed,
            },
            Self::Final { receipt, .. } => match receipt {
                FinalReceipt::Seen { completed_at } => MessageStatus::Seen { completed_at },
                FinalReceipt::Refused { reason } => MessageStatus::Refused { reason },
            },
        }
    }

    pub(crate) fn delivered_arrival(self) -> Option<Timestamp> {
        match self {
            Self::Queued => None,
            Self::Delivered { arrived_at } => Some(arrived_at),
            Self::Final { arrived_at, .. } => arrived_at,
        }
    }

    pub(crate) fn storage_tag(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Delivered { .. } => "delivered",
            Self::Final { receipt, .. } => match receipt {
                FinalReceipt::Seen { .. } => "seen",
                FinalReceipt::Refused { .. } => "refused",
            },
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectReducerState {
    pub(crate) subject: DirectMessageSubject,
    pub(crate) lifecycle: DirectLifecycle,
    /// When the still-waiting mark was handled, with its notice or by the deadline.
    pub(crate) still_waiting_notified_at: Option<Timestamp>,
    pub(crate) deadline_settled_at: Option<Timestamp>,
}

/// The one mark a direct message is next due at: the still-waiting mark until
/// it is handled, then the deadline mark. `cancel_due_at` stores this value.
pub(crate) fn active_due_mark(
    still_waiting_mark: Option<EngineTime>,
    still_waiting_notified_at: Option<Timestamp>,
    deadline_mark: EngineTime,
) -> EngineTime {
    match (still_waiting_mark, still_waiting_notified_at) {
        (Some(still_waiting_mark), None) => still_waiting_mark,
        (Some(_) | None, Some(_)) | (None, None) => deadline_mark,
    }
}

impl DirectReducerState {
    pub(crate) fn active_mark(&self) -> EngineTime {
        active_due_mark(
            self.subject.still_waiting_mark,
            self.still_waiting_notified_at,
            self.subject.deadline_mark,
        )
    }

    /// Settle whichever mark fired, with what the sender is told. A deadline
    /// already reached wins over an unsent still-waiting notice. Past the cutoff
    /// Central offers the message no longer, so a notice that late is dropped
    /// and only the ending at the deadline mark is told.
    fn settle_due_mark(&self, now: Timestamp) -> (Self, Option<mail::MessageOutcome>) {
        let arrived_at = self.lifecycle.delivered_arrival();
        let mut next = self.clone();
        next.still_waiting_notified_at = self
            .still_waiting_notified_at
            .or(self.subject.still_waiting_mark.map(|_| now));
        if now < self.subject.deadline_mark {
            let cutoff = self.subject.cutoff;
            let still_waiting = mail::MessageOutcome::StillWaiting { arrived_at, cutoff };
            return (next, (now < cutoff).then_some(still_waiting));
        }
        next.deadline_settled_at = Some(now);
        let outcome = arrived_at.map_or(mail::MessageOutcome::DeliveryNotConfirmed, |arrived_at| {
            mail::MessageOutcome::DeliveredSeenNotConfirmed { arrived_at }
        });
        (next, Some(outcome))
    }
}

impl StateTag for DirectReducerState {
    fn state_tag(&self) -> &'static str {
        self.lifecycle.storage_tag()
    }

    fn is_terminal(&self) -> bool {
        matches!(self.lifecycle, DirectLifecycle::Final { .. })
    }
}

#[derive(Clone, Debug)]
pub enum DirectMessageEvent {
    Due { occurrence: EngineTime },
    Receipt(mail::ReceiptKind),
}

impl EventTag for DirectMessageEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Due { .. } => "due",
            Self::Receipt(kind) => match kind {
                mail::ReceiptKind::Delivered { .. } => "delivered",
                mail::ReceiptKind::Seen { .. } => "seen",
                mail::ReceiptKind::Refused { .. } => "refused",
                mail::ReceiptKind::NotKnown {} => "not_known",
            },
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum DirectMessageEffect {
    TellSender(mail::MessageRecord),
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum DirectMessageRefusal {
    AlreadyRecorded,
    AlreadySettled,
    InvalidIdentifier,
}

impl RefusalTag for DirectMessageRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyRecorded => "already_recorded",
            Self::AlreadySettled => "already_settled",
            Self::InvalidIdentifier => "invalid_identifier",
        }
    }
}

impl From<NotUuidV7> for TransitionError<DirectMessageRefusal> {
    fn from(_: NotUuidV7) -> Self {
        Self::Domain(DirectMessageRefusal::InvalidIdentifier)
    }
}

fn tell_sender(
    subject: &DirectMessageSubject,
    outcome: mail::MessageOutcome,
    context: &mut Context<'_>,
) -> Result<Vec<DirectMessageEffect>, NotUuidV7> {
    let Some(session) = &subject.sender_session else {
        return Ok(vec![]);
    };
    let notice = queue_message(
        context,
        session.clone(),
        mail::MessageBody::DeliveryOutcome {
            message_id: subject.id.clone(),
            request_id: subject.sender_request_id.clone(),
            outcome,
        },
    )?;
    Ok(vec![DirectMessageEffect::TellSender(notice)])
}

type LifecycleChange = (DirectLifecycle, Option<mail::MessageOutcome>);

/// Covered receipts short-circuit the applying adapter so a replay writes nothing.
fn apply_receipt(
    prior: &DirectReducerState,
    receipt: mail::ReceiptKind,
) -> Result<LifecycleChange, TransitionError<DirectMessageRefusal>> {
    use mail::{MessageOutcome, ReceiptKind};

    let final_receipt = match receipt {
        ReceiptKind::Delivered { arrived_at } => {
            return match prior.lifecycle {
                DirectLifecycle::Queued => Ok((DirectLifecycle::Delivered { arrived_at }, None)),
                DirectLifecycle::Delivered { .. } | DirectLifecycle::Final { .. } => Err(
                    TransitionError::Domain(DirectMessageRefusal::AlreadyRecorded),
                ),
            };
        }
        ReceiptKind::Seen { completed_at } => FinalReceipt::Seen { completed_at },
        ReceiptKind::Refused { reason } => FinalReceipt::Refused { reason },
        ReceiptKind::NotKnown {} => {
            return Err(TransitionError::NotAllowed {
                state: prior.state_tag(),
                event: "not_known",
            });
        }
    };

    match prior.lifecycle {
        DirectLifecycle::Queued | DirectLifecycle::Delivered { .. } => {}
        DirectLifecycle::Final { receipt, .. } => {
            return Err(TransitionError::Domain(if receipt == final_receipt {
                DirectMessageRefusal::AlreadyRecorded
            } else {
                DirectMessageRefusal::AlreadySettled
            }));
        }
    }

    let outcome = match (final_receipt, prior.deadline_settled_at) {
        (FinalReceipt::Refused { reason }, None) => Some(MessageOutcome::Refused { reason }),
        (FinalReceipt::Seen { .. }, None | Some(_)) | (FinalReceipt::Refused { .. }, Some(_)) => {
            None
        }
    };
    Ok((
        DirectLifecycle::Final {
            receipt: final_receipt,
            arrived_at: prior.lifecycle.delivered_arrival(),
        },
        outcome,
    ))
}

const fn direct_transition_edge(
    from: &'static str,
    event: &'static str,
    to: &'static str,
    terminal: bool,
) -> Transition {
    Transition {
        from,
        event,
        to,
        terminal,
    }
}

impl Machine for DirectMessage {
    const KIND: MachineKind = MachineKind("direct_message");
    type State = DirectReducerState;
    type Event = DirectMessageEvent;
    type Effect = DirectMessageEffect;
    type Error = DirectMessageRefusal;

    fn transition(
        state: &DirectReducerState,
        event: DirectMessageEvent,
        context: &mut Context<'_>,
    ) -> Result<(DirectReducerState, Vec<DirectMessageEffect>), TransitionError<DirectMessageRefusal>>
    {
        let (next, outcome) = match event {
            DirectMessageEvent::Receipt(receipt) => {
                let (lifecycle, outcome) = apply_receipt(state, receipt)?;
                let next = DirectReducerState {
                    lifecycle,
                    ..state.clone()
                };
                (next, outcome)
            }
            DirectMessageEvent::Due { occurrence } => {
                if Self::next_due(state) != Some(occurrence) || context.now < occurrence {
                    return Err(TransitionError::Stale);
                }
                state.settle_due_mark(context.now)
            }
        };
        let effects = match outcome {
            Some(outcome) => tell_sender(&state.subject, outcome, context)?,
            None => vec![],
        };
        Ok((next, effects))
    }

    fn transitions() -> &'static [Transition] {
        const EDGES: &[Transition] = &[
            direct_transition_edge("queued", "delivered", "delivered", false),
            direct_transition_edge("queued", "seen", "seen", true),
            direct_transition_edge("queued", "refused", "refused", true),
            direct_transition_edge("queued", "due", "queued", false),
            direct_transition_edge("delivered", "seen", "seen", true),
            direct_transition_edge("delivered", "refused", "refused", true),
            direct_transition_edge("delivered", "due", "delivered", false),
        ];
        EDGES
    }

    fn next_due(state: &DirectReducerState) -> Option<EngineTime> {
        match (state.lifecycle, state.deadline_settled_at) {
            (DirectLifecycle::Queued | DirectLifecycle::Delivered { .. }, None) => {
                Some(state.active_mark())
            }
            (DirectLifecycle::Queued | DirectLifecycle::Delivered { .. }, Some(_))
            | (DirectLifecycle::Final { .. }, None | Some(_)) => None,
        }
    }
}

/// On a receipt at or after a mark, settle that mark first using the evidence
/// already stored. A capped batch may not have visited it yet. Reaching the
/// deadline settles both marks in one step, so at most two marks fire here.
///
/// The sender is told a message "still waits" only while it does: a receipt
/// that ends the message in this same commit replaces that notice.
pub(super) fn apply_message_event(
    prior: &DirectReducerState,
    event: DirectMessageEvent,
    context: &mut Context<'_>,
) -> Result<(DirectReducerState, Vec<DirectMessageEffect>), TransitionError<DirectMessageRefusal>> {
    if !matches!(event, DirectMessageEvent::Receipt(_)) {
        return DirectMessage::transition(prior, event, context);
    }
    let mut settled = prior.clone();
    let mut effects = Vec::new();
    while let Some(occurrence) =
        DirectMessage::next_due(&settled).filter(|mark| *mark <= context.now)
    {
        let (next, due_effects) =
            DirectMessage::transition(&settled, DirectMessageEvent::Due { occurrence }, context)?;
        settled = next;
        effects.extend(due_effects);
    }
    let marks_changed = settled != *prior;
    match DirectMessage::transition(&settled, event, context) {
        Ok((updated, receipt_effects)) => {
            if updated.is_terminal() && updated.deadline_settled_at.is_none() {
                effects.clear();
            }
            effects.extend(receipt_effects);
            Ok((updated, effects))
        }
        Err(TransitionError::Domain(DirectMessageRefusal::AlreadyRecorded)) if marks_changed => {
            Ok((settled, effects))
        }
        Err(other) => Err(other),
    }
}

#[cfg(test)]
#[path = "direct_message_test.rs"]
mod tests;
