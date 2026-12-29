//! Per-board-notice handover decisions. Custody commits each step before running its effect.
//!
//! A board notice follows the direct notice's single-writer order: every waiting notice for one
//! session is claimed together, offered as one notice, and its outcome recorded. A write that
//! may have happened is never offered again, and one that definitely did not happen waits for
//! the next mark until 24 hours after arrival.

#![deny(clippy::wildcard_enum_match_arm)]

use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_machine_core_store::{
    BoardNoticeHandoff, BoardNoticeHandoffChange, BoardNoticeHandoffRow, NoticeAttemptId,
};

use crate::handover::{HandoverError, NoticeWriteOutcome};

/// The handover step of one kept board notice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BoardNoticeStep(pub BoardNoticeHandoff);

impl StateTag for BoardNoticeStep {
    fn state_tag(&self) -> &'static str {
        match self.0 {
            BoardNoticeHandoff::Waiting => "Waiting",
            BoardNoticeHandoff::Writing { .. } => "Writing",
            BoardNoticeHandoff::NotKnown => "NotKnown",
            BoardNoticeHandoff::Handed => "Handed",
            BoardNoticeHandoff::Expired => "Expired",
        }
    }

    /// A handed notice is done. A notice that may have reached its session is never offered
    /// again.
    fn is_terminal(&self) -> bool {
        match self.0 {
            BoardNoticeHandoff::Expired
            | BoardNoticeHandoff::Handed
            | BoardNoticeHandoff::NotKnown => true,
            BoardNoticeHandoff::Waiting | BoardNoticeHandoff::Writing { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoardNoticeEvent {
    /// The target session is ready at a mark.
    Claim {
        attempt: NoticeAttemptId,
    },
    WriteFinished {
        attempt: NoticeAttemptId,
        outcome: NoticeWriteOutcome,
    },
    /// Custody restarted while a write was outstanding.
    RecoverWriting,
    Expire,
}

impl EventTag for BoardNoticeEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Claim { .. } => "Claim",
            Self::WriteFinished { .. } => "WriteFinished",
            Self::Expire => "Expire",
            Self::RecoverWriting => "RecoverWriting",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoardNoticeEffect {
    OfferBoardNotice,
}

/// The board-notice handover refuses no event for a domain reason; it only rejects stale or
/// undeclared steps.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum BoardNoticeRefusal {}

impl RefusalTag for BoardNoticeRefusal {
    fn refusal_tag(&self) -> &'static str {
        match *self {}
    }
}

pub struct BoardNoticeMachine;

impl StateMachine for BoardNoticeMachine {
    type State = BoardNoticeStep;
    type Event = BoardNoticeEvent;
    type Effect = BoardNoticeEffect;
    type Error = BoardNoticeRefusal;

    fn transition(state: &BoardNoticeStep, event: BoardNoticeEvent) -> StateMachineResult<Self> {
        use BoardNoticeEvent::{Claim, Expire, RecoverWriting, WriteFinished};
        use BoardNoticeHandoff::{Expired, Handed, NotKnown, Waiting, Writing};

        let (next, effects) = match (state.0, event) {
            (Waiting, Expire) => (Expired, vec![]),
            (Waiting, Claim { attempt }) => (
                Writing { attempt },
                vec![BoardNoticeEffect::OfferBoardNotice],
            ),
            (Writing { attempt: active }, WriteFinished { attempt, outcome }) => {
                if active != attempt {
                    return Err(TransitionError::Stale);
                }
                match outcome {
                    NoticeWriteOutcome::Written { .. } => (Handed, vec![]),
                    // Nothing was written: the session was busy, closed or refused the steer.
                    // The notice stays waiting for a later mark.
                    NoticeWriteOutcome::DefinitelyNotWritten(_)
                    | NoticeWriteOutcome::SteerNotInjected
                    | NoticeWriteOutcome::SteerRefused => (Waiting, vec![]),
                    NoticeWriteOutcome::SteerPendingPickup | NoticeWriteOutcome::NotKnown(_) => {
                        (NotKnown, vec![])
                    }
                }
            }
            (Writing { .. }, RecoverWriting) => (NotKnown, vec![]),
            (Waiting | NotKnown | Handed | Expired, WriteFinished { .. }) => {
                return Err(TransitionError::Stale);
            }
            (Writing { .. } | NotKnown | Handed | Expired, Claim { .. } | Expire)
            | (Waiting | NotKnown | Handed | Expired, RecoverWriting) => {
                return Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                });
            }
        };
        Ok((BoardNoticeStep(next), effects))
    }

    fn transitions() -> &'static [Transition] {
        const TRANSITIONS: &[Transition] = &[
            edge("Waiting", "Expire", "Expired", true),
            edge("Waiting", "Claim", "Writing", false),
            edge("Writing", "WriteFinished", "Handed", true),
            edge("Writing", "WriteFinished", "Waiting", false),
            edge("Writing", "WriteFinished", "NotKnown", true),
            edge("Writing", "RecoverWriting", "NotKnown", true),
        ];
        TRANSITIONS
    }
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

/// The committed changes for one session's board notices, and whether the claim must be
/// offered. Any row the event does not apply to fails the whole session's batch.
pub(crate) fn board_notice_changes_for(
    rows: &[BoardNoticeHandoffRow],
    event: BoardNoticeEvent,
) -> Result<(Vec<BoardNoticeHandoffChange>, bool), HandoverError> {
    let mut offer = false;
    let mut changes = Vec::with_capacity(rows.len());
    for row in rows {
        let (next, effects) = BoardNoticeMachine::transition(&BoardNoticeStep(row.handoff), event)
            .map_err(|_| HandoverError::Transition)?;
        offer |= effects.contains(&BoardNoticeEffect::OfferBoardNotice);
        changes.push(BoardNoticeHandoffChange {
            message_id: row.message_id.clone(),
            expected: row.handoff,
            next: next.0,
        });
    }
    Ok((changes, offer))
}

#[cfg(test)]
#[path = "board_notice_handover_test.rs"]
mod tests;
