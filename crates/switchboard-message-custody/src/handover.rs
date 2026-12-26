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
            DirectHandoff::Writing { .. } => "Writing",
            DirectHandoff::NotKnown => "NotKnown",
            DirectHandoff::NotSeen { .. } => "NotSeen",
            DirectHandoff::NoticeRefused { .. } => "NoticeRefused",
            DirectHandoff::Seen { .. } => "Seen",
        }
    }

    /// Seen and a refused notice settle once central answers the receipt
    /// they owe. NotKnown stays readable and is never offered again; central
    /// settles it at its deadline as delivered, not seen.
    fn is_terminal(&self) -> bool {
        match self.phase {
            DirectHandoff::NotSeen { .. } | DirectHandoff::NotKnown => true,
            DirectHandoff::NoticeRefused { receipt, .. } | DirectHandoff::Seen { receipt, .. } => {
                !matches!(receipt, HandoffReceiptState::Owed)
            }
            DirectHandoff::Waiting | DirectHandoff::Writing { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeWriteOutcome {
    Written {
        taken_at: Timestamp,
    },
    /// The provider requires a new prompt and did not accept the steer.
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
    RecoverWriting,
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
            Self::RecoverWriting => "RecoverWriting",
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
        use DirectHandoff::{NotKnown, NotSeen, NoticeRefused, Seen, Waiting, Writing};
        use HandoffEvent::{
            Cutoff, EligibleAtMark, ReceiptAnswered, RecoverWriting, SessionClosed, WriteFinished,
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
                // messages/D11: a notice written into the session before expiry
                // is the only way a message becomes Seen.
                match outcome {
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
            (Writing { .. }, RecoverWriting) => (NotKnown, vec![]),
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
            (
                Writing { .. } | NotKnown | NotSeen { .. } | NoticeRefused { .. } | Seen { .. },
                SessionClosed,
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
            edge("Waiting", "SessionClosed", "NotSeen", true),
            edge("Waiting", "EligibleAtMark", "Writing", false),
            edge("Waiting", "EligibleAtMark", "NotSeen", true),
            edge("Waiting", "Cutoff", "NotSeen", true),
            edge("Writing", "Cutoff", "Writing", false),
            edge("Writing", "WriteFinished", "Waiting", false),
            edge("Writing", "WriteFinished", "NotSeen", true),
            edge("Writing", "WriteFinished", "NoticeRefused", false),
            edge("Writing", "WriteFinished", "Seen", false),
            edge("Writing", "WriteFinished", "NotKnown", true),
            edge("Writing", "RecoverWriting", "NotKnown", true),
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
