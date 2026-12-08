//! Declared transitions for one Central-to-Mac call correlation on one connection.
#![deny(clippy::wildcard_enum_match_arm)]

use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

/// Maximum Central-to-Mac calls handed over and not yet taken for writing on one connection.
pub const MAX_OPEN_MAC_CALLS: usize = 64;

/// Maximum distinct Central-to-Mac call correlation IDs seen on one connection before reconnecting.
pub const MAX_SEEN_MAC_CALLS: usize = 4096;

/// Maximum `ApprovalNotice` calls open at once on one connection (`approvals/R51`). A notice past
/// this is refused `CentralFault` at admission, so notices never hold more than 8 of the
/// `MAX_OPEN_MAC_CALLS` slots and the other 56 stay free for every other call kind.
pub const MAX_OPEN_APPROVAL_NOTICES: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCallPhase {
    Unseen,
    Refused,
    HandedOver,
    Writing,
    Written,
    Ended,
}

impl StateTag for MacCallPhase {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Unseen => "unseen",
            Self::Refused => "refused",
            Self::HandedOver => "handed_over",
            Self::Writing => "writing",
            Self::Written => "written",
            Self::Ended => "ended",
        }
    }

    fn is_terminal(&self) -> bool {
        *self == Self::Ended
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCallEvent {
    RefuseByLink,
    HandOver,
    BeginWrite,
    /// The write was given up before the transport accepted any of its bytes: the answer
    /// waits to be written again.
    WriteUntouched,
    FlushCompleted,
    WriteNotFlushed,
    AnswerDropped,
    ConnectionEnded,
}

impl EventTag for MacCallEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::RefuseByLink => "refuse_by_link",
            Self::HandOver => "hand_over",
            Self::BeginWrite => "begin_write",
            Self::WriteUntouched => "write_untouched",
            Self::FlushCompleted => "flush_completed",
            Self::WriteNotFlushed => "write_not_flushed",
            Self::AnswerDropped => "answer_dropped",
            Self::ConnectionEnded => "connection_ended",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCallEffect {
    CloseConnection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCallPhaseRefusal {
    WrongPhase,
}

impl RefusalTag for MacCallPhaseRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::WrongPhase => "wrong_phase",
        }
    }
}

/// Per-correlation lifecycle in a connection's Central-to-Mac handler table.
pub struct MacCallPolicy;

impl StateMachine for MacCallPolicy {
    type State = MacCallPhase;
    type Event = MacCallEvent;
    type Effect = MacCallEffect;
    type Error = MacCallPhaseRefusal;

    fn transition(state: &MacCallPhase, event: MacCallEvent) -> StateMachineResult<Self> {
        use MacCallEffect as Effect;
        use MacCallEvent as Event;
        use MacCallPhase as Phase;

        match (*state, event) {
            (Phase::Unseen, Event::RefuseByLink) => Ok((Phase::Refused, vec![])),
            (Phase::Unseen, Event::HandOver) => Ok((Phase::HandedOver, vec![])),
            (Phase::HandedOver, Event::BeginWrite) => Ok((Phase::Writing, vec![])),
            (Phase::HandedOver, Event::AnswerDropped) => {
                Ok((Phase::Ended, vec![Effect::CloseConnection]))
            }
            (Phase::HandedOver, Event::ConnectionEnded) => Ok((Phase::Ended, vec![])),
            (Phase::Writing, Event::WriteUntouched) => Ok((Phase::HandedOver, vec![])),
            (Phase::Writing, Event::FlushCompleted) => Ok((Phase::Written, vec![])),
            (Phase::Writing, Event::WriteNotFlushed) => {
                Ok((Phase::Ended, vec![Effect::CloseConnection]))
            }
            (Phase::Writing, Event::ConnectionEnded) => Ok((Phase::Ended, vec![])),
            (Phase::Refused | Phase::Written, Event::ConnectionEnded) => Ok((Phase::Ended, vec![])),
            (Phase::Ended, _) => Err(TransitionError::Stale),
            (
                Phase::Unseen,
                Event::BeginWrite
                | Event::WriteUntouched
                | Event::FlushCompleted
                | Event::WriteNotFlushed
                | Event::AnswerDropped
                | Event::ConnectionEnded,
            )
            | (
                Phase::Refused | Phase::Written,
                Event::RefuseByLink
                | Event::HandOver
                | Event::BeginWrite
                | Event::WriteUntouched
                | Event::FlushCompleted
                | Event::WriteNotFlushed
                | Event::AnswerDropped,
            )
            | (
                Phase::HandedOver,
                Event::RefuseByLink
                | Event::HandOver
                | Event::WriteUntouched
                | Event::FlushCompleted
                | Event::WriteNotFlushed,
            )
            | (
                Phase::Writing,
                Event::RefuseByLink | Event::HandOver | Event::BeginWrite | Event::AnswerDropped,
            ) => Err(TransitionError::Domain(MacCallPhaseRefusal::WrongPhase)),
        }
    }

    fn transitions() -> &'static [Transition] {
        const EDGES: &[Transition] = &[
            edge("unseen", "refuse_by_link", "refused", false),
            edge("unseen", "hand_over", "handed_over", false),
            edge("handed_over", "begin_write", "writing", false),
            edge("handed_over", "answer_dropped", "ended", true),
            edge("handed_over", "connection_ended", "ended", true),
            edge("writing", "write_untouched", "handed_over", false),
            edge("writing", "flush_completed", "written", false),
            edge("writing", "write_not_flushed", "ended", true),
            edge("writing", "connection_ended", "ended", true),
            edge("refused", "connection_ended", "ended", true),
            edge("written", "connection_ended", "ended", true),
        ];
        EDGES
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

#[cfg(test)]
#[path = "mac_call_policy_test.rs"]
mod tests;
