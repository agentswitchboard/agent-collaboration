//! Custody of one authorization's pending cancel drain.
#![deny(clippy::wildcard_enum_match_arm)]
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelWaitState {
    Absent,
    Pending,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelWaitEvent {
    Begin,
    Take,
    Discard,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelWaitRefusal {
    NotPending,
}

impl StateTag for CancelWaitState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Pending => "pending",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}
impl EventTag for CancelWaitEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Begin => "begin",
            Self::Take => "take",
            Self::Discard => "discard",
        }
    }
}
impl RefusalTag for CancelWaitRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::NotPending => "not_pending",
        }
    }
}
pub struct CancelWaitMachine;
impl CancelWaitMachine {
    pub(super) fn reduce(
        state: CancelWaitState,
        event: CancelWaitEvent,
    ) -> Result<CancelWaitState, CancelWaitRefusal> {
        use CancelWaitEvent::{Begin, Discard, Take};
        use CancelWaitState::{Absent, Pending};
        match (state, event) {
            (Absent | Pending, Begin) => Ok(Pending),
            (Pending, Take | Discard) => Ok(Absent),
            (Absent, Take | Discard) => Err(CancelWaitRefusal::NotPending),
        }
    }
}
impl StateMachine for CancelWaitMachine {
    type State = CancelWaitState;
    type Event = CancelWaitEvent;
    type Effect = ();
    type Error = CancelWaitRefusal;
    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        Self::reduce(*state, event)
            .map(|next| (next, Vec::new()))
            .map_err(TransitionError::Domain)
    }
    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "absent",
                event: "begin",
                to: "pending",
                terminal: false,
            },
            Transition {
                from: "pending",
                event: "begin",
                to: "pending",
                terminal: false,
            },
            Transition {
                from: "pending",
                event: "take",
                to: "absent",
                terminal: false,
            },
            Transition {
                from: "pending",
                event: "discard",
                to: "absent",
                terminal: false,
            },
        ]
    }
}
#[cfg(test)]
#[path = "cancel_wait_machine_test.rs"]
mod tests;
