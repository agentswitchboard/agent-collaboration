//! Per-message D4 handover decisions. Custody commits transitions before running effects.

#![deny(clippy::wildcard_enum_match_arm)]

use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffChange, DirectHandoffRow, HandoffReceiptRejection,
    HandoffReceiptState, NoticeAttemptId, NoticeRefusalReason,
};
use workspace_model::{Timestamp, central_mail::ReceiptResult};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handoff {
    pub expires_at: Timestamp,
    pub phase: DirectHandoff,
}

impl From<&DirectHandoffRow> for Handoff {
    fn from(row: &DirectHandoffRow) -> Self {
        Self {
            expires_at: row.expires_at,
            phase: row.handoff,
        }
    }
}

impl StateTag for Handoff {
    fn state_tag(&self) -> &'static str {
        match self.phase {
            DirectHandoff::Waiting => "Waiting",
            DirectHandoff::PendingPickup { .. } => "PendingPickup",
            DirectHandoff::Writing { .. } => "Writing",
            DirectHandoff::NotKnown => "NotKnown",
            DirectHandoff::NotSeen { .. } => "NotSeen",
            DirectHandoff::NoticeRefused { .. } => "NoticeRefused",
            DirectHandoff::Seen { .. } => "Seen",
        }
    }

    /// Seen and a refused notice settle once central answers the receipt
    /// they owe. NotSeen and NotKnown are never offered again, but the message
    /// stays readable, and the session reading it still makes it Seen.
    fn is_terminal(&self) -> bool {
        match self.phase {
            DirectHandoff::NoticeRefused { receipt, .. } | DirectHandoff::Seen { receipt, .. } => {
                !matches!(receipt, HandoffReceiptState::Owed)
            }
            DirectHandoff::Waiting
            | DirectHandoff::PendingPickup { .. }
            | DirectHandoff::Writing { .. }
            | DirectHandoff::NotSeen { .. }
            | DirectHandoff::NotKnown => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeWriteOutcome {
    SteerPendingPickup,
    Written {
        taken_at: Timestamp,
    },
    /// The provider took nothing in and may take a later notice: it requires a new
    /// prompt, or waits for the answer to one of its own asks.
    SteerNotInjected,
    /// The provider explicitly refused the steer.
    SteerRefused,
    DefinitelyNotWritten(NoticePreTakeRefusal),
    NotKnown(NoticeUncertainty),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticePreTakeRefusal {
    CannotSteer,
    RunChanged,
    Expired,
    Retired,
    RejectedBeforeTake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeUncertainty {
    WriterOutcomeLost,
    UnitRetiredBeforeOutcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandoffEvent {
    SessionClosed,
    EligibleAtMark {
        attempt: NoticeAttemptId,
        now: Timestamp,
    },
    Cutoff {
        now: Timestamp,
    },
    WriteFinished {
        attempt: NoticeAttemptId,
        outcome: NoticeWriteOutcome,
        now: Timestamp,
    },
    PickupConfirmed {
        attempt: NoticeAttemptId,
        completed_at: Timestamp,
    },
    PickupLost {
        attempt: NoticeAttemptId,
        reason: Option<switchboard_machine_core_store::NotSeenReason>,
    },
    RecoverWriting,
    /// The session the message is for received its text from its inbox.
    ReadBySession {
        now: Timestamp,
    },
    /// Central answered the Seen or notice-refusal receipt the row owes.
    ReceiptAnswered {
        result: ReceiptResult,
    },
}

impl EventTag for HandoffEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::SessionClosed => "SessionClosed",
            Self::EligibleAtMark { .. } => "EligibleAtMark",
            Self::Cutoff { .. } => "Cutoff",
            Self::WriteFinished { .. } => "WriteFinished",
            Self::PickupConfirmed { .. } => "PickupConfirmed",
            Self::PickupLost { .. } => "PickupLost",
            Self::RecoverWriting => "RecoverWriting",
            Self::ReadBySession { .. } => "ReadBySession",
            Self::ReceiptAnswered { .. } => "ReceiptAnswered",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandoffEffect {
    OfferClaimedNotice,
    WakeReceiptPump,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum HandoffRefusal {
    #[error("the inbox cutoff has not been reached")]
    CutoffNotReached,
    #[error("the writer reported a notice take at or after its delivery cutoff")]
    TakeOutsideDeliveryWindow,
}

#[derive(Debug, thiserror::Error)]
pub enum HandoverError {
    #[error("inbox handover storage failed")]
    Inbox(#[from] crate::inbox_error::InboxCustodyError),
    #[error("inbox handover returned an invalid transition")]
    Transition,
    #[error("inbox handover attempted to offer an empty notice")]
    EmptyClaim(#[from] EmptyNoticeClaim),
}

#[derive(Debug, thiserror::Error)]
#[error("a notice claim must cover at least one inbox message")]
pub struct EmptyNoticeClaim;

impl RefusalTag for HandoffRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::CutoffNotReached => "CutoffNotReached",
            Self::TakeOutsideDeliveryWindow => "TakeOutsideDeliveryWindow",
        }
    }
}

pub struct DirectHandoffMachine;

impl StateMachine for DirectHandoffMachine {
    type State = Handoff;
    type Event = HandoffEvent;
    type Effect = HandoffEffect;
    type Error = HandoffRefusal;

    fn transition(state: &Handoff, event: HandoffEvent) -> StateMachineResult<Self> {
        use DirectHandoff::{
            NotKnown, NotSeen, NoticeRefused, PendingPickup, Seen, Waiting, Writing,
        };
        use HandoffEvent::{
            Cutoff, EligibleAtMark, PickupConfirmed, PickupLost, ReadBySession, ReceiptAnswered,
            RecoverWriting, SessionClosed, WriteFinished,
        };
        use HandoffReceiptState::{Owed, Recorded, Rejected};

        let (phase, effects) = match (state.phase, event) {
            (Waiting, SessionClosed) => (
                NotSeen {
                    reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
                },
                vec![],
            ),
            (Waiting, EligibleAtMark { attempt, now }) if now < state.expires_at => {
                (Writing { attempt }, vec![HandoffEffect::OfferClaimedNotice])
            }
            (Waiting, EligibleAtMark { .. }) => (NotSeen { reason: None }, vec![]),
            (Waiting | Writing { .. }, Cutoff { now }) if now < state.expires_at => {
                return Err(TransitionError::Domain(HandoffRefusal::CutoffNotReached));
            }
            (Waiting, Cutoff { .. }) => (NotSeen { reason: None }, vec![]),
            // A take may already have happened. The cutoff closes admission,
            // but does not replace evidence from the outstanding attempt.
            (Writing { .. }, Cutoff { .. }) => (state.phase, vec![]),
            (
                Writing { attempt: active },
                WriteFinished {
                    attempt,
                    outcome,
                    now,
                },
            ) => {
                if active != attempt {
                    return Err(TransitionError::Stale);
                }
                // A notice counts only when it was written before expiry.
                match outcome {
                    NoticeWriteOutcome::SteerPendingPickup => (PendingPickup { attempt }, vec![]),
                    NoticeWriteOutcome::Written { taken_at } if taken_at < state.expires_at => {
                        seen(taken_at)
                    }
                    NoticeWriteOutcome::Written { .. } => {
                        return Err(TransitionError::Domain(
                            HandoffRefusal::TakeOutsideDeliveryWindow,
                        ));
                    }
                    // Nothing is held for a later notice; the owed refusal
                    // receipt tells the sender through central. A provider that
                    // refuses the steer after the take wrote nothing either.
                    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
                    | NoticeWriteOutcome::SteerRefused => (
                        NoticeRefused {
                            reason: NoticeRefusalReason::CannotSteer,
                            receipt: Owed,
                        },
                        vec![HandoffEffect::WakeReceiptPump],
                    ),
                    NoticeWriteOutcome::DefinitelyNotWritten(_)
                    | NoticeWriteOutcome::SteerNotInjected
                        if now < state.expires_at =>
                    {
                        (Waiting, vec![])
                    }
                    NoticeWriteOutcome::DefinitelyNotWritten(_)
                    | NoticeWriteOutcome::SteerNotInjected => (NotSeen { reason: None }, vec![]),
                    NoticeWriteOutcome::NotKnown(_) => (NotKnown, vec![]),
                }
            }
            (
                PendingPickup { attempt: active },
                PickupConfirmed {
                    attempt,
                    completed_at,
                },
            ) => {
                if active != attempt {
                    return Err(TransitionError::Stale);
                }
                if completed_at >= state.expires_at {
                    return Err(TransitionError::Domain(
                        HandoffRefusal::TakeOutsideDeliveryWindow,
                    ));
                }
                seen(completed_at)
            }
            (
                PendingPickup { attempt: active },
                WriteFinished {
                    attempt,
                    outcome: NoticeWriteOutcome::SteerRefused,
                    ..
                },
            ) => {
                if active != attempt {
                    return Err(TransitionError::Stale);
                }
                (
                    NoticeRefused {
                        reason: NoticeRefusalReason::CannotSteer,
                        receipt: Owed,
                    },
                    vec![HandoffEffect::WakeReceiptPump],
                )
            }
            (PendingPickup { attempt: active }, PickupLost { attempt, reason }) => {
                if active != attempt {
                    return Err(TransitionError::Stale);
                }
                if reason.is_some() {
                    (NotSeen { reason }, vec![])
                } else {
                    (Waiting, vec![])
                }
            }
            (PendingPickup { .. }, SessionClosed) => (
                NotSeen {
                    reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
                },
                vec![],
            ),
            (
                Waiting
                | Writing { .. }
                | NotKnown
                | NotSeen { .. }
                | NoticeRefused { .. }
                | Seen { .. },
                PickupConfirmed { .. } | PickupLost { .. },
            ) => return Err(TransitionError::Stale),
            (Writing { .. } | PendingPickup { .. }, RecoverWriting) => (NotKnown, vec![]),
            // "inbox to session sent is seen" (owner, messages/D11): the text itself
            // reached the session, so no notice is owed and expiry does not matter.
            (Waiting | NotKnown | NotSeen { .. }, ReadBySession { now }) => seen(now),
            (
                Seen {
                    completed_at,
                    receipt: Owed,
                },
                ReceiptAnswered { result },
            ) => (
                Seen {
                    completed_at,
                    receipt: receipt_answer(result),
                },
                vec![],
            ),
            (
                NoticeRefused {
                    reason,
                    receipt: Owed,
                },
                ReceiptAnswered { result },
            ) => (
                NoticeRefused {
                    reason,
                    receipt: receipt_answer(result),
                },
                vec![],
            ),
            (
                Waiting | NotKnown | NotSeen { .. } | NoticeRefused { .. } | Seen { .. },
                WriteFinished { .. },
            ) => {
                return Err(TransitionError::Stale);
            }
            // An outstanding attempt keeps its own evidence, and a settled row its answer.
            (
                Writing { .. } | NotKnown | NotSeen { .. } | NoticeRefused { .. } | Seen { .. },
                SessionClosed,
            )
            | (Writing { .. } | NoticeRefused { .. } | Seen { .. }, ReadBySession { .. })
            | (
                PendingPickup { .. },
                EligibleAtMark { .. }
                | ReceiptAnswered { .. }
                | WriteFinished { .. }
                | Cutoff { .. }
                | ReadBySession { .. },
            )
            | (Waiting, RecoverWriting)
            | (Writing { .. }, EligibleAtMark { .. })
            | (NotKnown, EligibleAtMark { .. } | Cutoff { .. } | RecoverWriting)
            | (Waiting | Writing { .. } | NotKnown | NotSeen { .. }, ReceiptAnswered { .. })
            | (
                Seen {
                    receipt: Recorded | Rejected { .. },
                    ..
                }
                | NoticeRefused {
                    receipt: Recorded | Rejected { .. },
                    ..
                },
                ReceiptAnswered { .. },
            )
            | (
                NotSeen { .. } | NoticeRefused { .. } | Seen { .. },
                EligibleAtMark { .. } | Cutoff { .. } | RecoverWriting,
            ) => {
                return Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                });
            }
        };
        Ok((Handoff { phase, ..*state }, effects))
    }

    fn transitions() -> &'static [Transition] {
        const TRANSITIONS: &[Transition] = &[
            edge("Writing", "WriteFinished", "PendingPickup", false),
            edge("PendingPickup", "WriteFinished", "NoticeRefused", false),
            edge("PendingPickup", "RecoverWriting", "NotKnown", false),
            edge("PendingPickup", "SessionClosed", "NotSeen", false),
            edge("PendingPickup", "PickupConfirmed", "Seen", false),
            edge("PendingPickup", "PickupLost", "Waiting", false),
            edge("PendingPickup", "PickupLost", "NotSeen", false),
            edge("Waiting", "SessionClosed", "NotSeen", false),
            edge("Waiting", "EligibleAtMark", "Writing", false),
            edge("Waiting", "EligibleAtMark", "NotSeen", false),
            edge("Waiting", "Cutoff", "NotSeen", false),
            edge("Waiting", "ReadBySession", "Seen", false),
            edge("Writing", "Cutoff", "Writing", false),
            edge("Writing", "WriteFinished", "Waiting", false),
            edge("Writing", "WriteFinished", "NotSeen", false),
            edge("Writing", "WriteFinished", "NoticeRefused", false),
            edge("Writing", "WriteFinished", "Seen", false),
            edge("Writing", "WriteFinished", "NotKnown", false),
            edge("Writing", "RecoverWriting", "NotKnown", false),
            edge("NotKnown", "ReadBySession", "Seen", false),
            edge("NotSeen", "ReadBySession", "Seen", false),
            edge("Seen", "ReceiptAnswered", "Seen", true),
            edge("NoticeRefused", "ReceiptAnswered", "NoticeRefused", true),
        ];
        TRANSITIONS
    }
}

pub(crate) fn receipt_answer(result: ReceiptResult) -> HandoffReceiptState {
    match result {
        ReceiptResult::Recorded => HandoffReceiptState::Recorded,
        ReceiptResult::AlreadySettled => HandoffReceiptState::Rejected {
            reason: HandoffReceiptRejection::AlreadySettled,
        },
        ReceiptResult::NoSuchMessage => HandoffReceiptState::Rejected {
            reason: HandoffReceiptRejection::NoSuchMessage,
        },
        ReceiptResult::NotApplicable => HandoffReceiptState::Rejected {
            reason: HandoffReceiptRejection::NotApplicable,
        },
    }
}

fn seen(completed_at: Timestamp) -> (DirectHandoff, Vec<HandoffEffect>) {
    (
        DirectHandoff::Seen {
            completed_at,
            receipt: HandoffReceiptState::Owed,
        },
        vec![HandoffEffect::WakeReceiptPump],
    )
}

const fn edge(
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

pub(super) fn changes_for(
    rows: &[DirectHandoffRow],
    event: HandoffEvent,
) -> Result<(Vec<DirectHandoffChange>, bool), HandoverError> {
    let mut offer = false;
    let mut changes = Vec::with_capacity(rows.len());
    for row in rows {
        let (next, effects) = DirectHandoffMachine::transition(&Handoff::from(row), event)
            .map_err(|_| HandoverError::Transition)?;
        offer |= effects.contains(&HandoffEffect::OfferClaimedNotice);
        changes.push(DirectHandoffChange {
            message_id: row.message_id.clone(),
            expected: row.handoff,
            next: next.phase,
        });
    }
    Ok((changes, offer))
}

#[cfg(test)]
#[path = "handover_test.rs"]
mod tests;
