//! Link recovery, request custody and turn attribution have separate lifetimes.
#![deny(clippy::wildcard_enum_match_arm)]
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
#[derive(Debug)]
pub struct InvalidMove;
impl RefusalTag for InvalidMove {
    fn refusal_tag(&self) -> &'static str {
        "invalid_move"
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    CheckingChild,
    Reconnecting,
    HarnessGone,
    Resuming,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    Cut,
    Alive,
    Gone,
    Opened,
    Failed,
    Loaded,
}
impl StateTag for LinkState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::CheckingChild => "CheckingChild",
            Self::Reconnecting => "Reconnecting",
            Self::HarnessGone => "HarnessGone",
            Self::Resuming => "Resuming",
        }
    }
    fn is_terminal(&self) -> bool {
        matches!(self, Self::HarnessGone)
    }
}
impl EventTag for LinkEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Alive => "Alive",
            Self::Gone => "Gone",
            Self::Opened => "Opened",
            Self::Failed => "Failed",
            Self::Loaded => "Loaded",
        }
    }
}

#[cfg(test)]
#[path = "machines_test.rs"]
mod tests;
pub struct CodexReconnectMachine;
impl StateMachine for CodexReconnectMachine {
    type State = LinkState;
    type Event = LinkEvent;
    type Effect = ();
    type Error = InvalidMove;
    fn transition(state: &LinkState, event: LinkEvent) -> StateMachineResult<Self> {
        use LinkEvent as E;
        use LinkState as S;
        match (*state, event) {
            (S::Connected, e) => match e {
                E::Cut => Ok((S::CheckingChild, vec![])),
                E::Alive => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Gone => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Opened => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Failed => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Loaded => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::CheckingChild, e) => match e {
                E::Cut => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Alive => Ok((S::Reconnecting, vec![])),
                E::Gone => Ok((S::HarnessGone, vec![])),
                E::Opened => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Failed => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Loaded => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::Reconnecting, e) => match e {
                E::Cut => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Alive => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Gone => Ok((S::HarnessGone, vec![])),
                E::Opened => Ok((S::Resuming, vec![])),
                E::Failed => Ok((S::CheckingChild, vec![])),
                E::Loaded => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::HarnessGone, e) => match e {
                E::Cut => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Alive => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Gone => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Opened => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Failed => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Loaded => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::Resuming, e) => match e {
                E::Cut => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Alive => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Gone => Ok((S::HarnessGone, vec![])),
                E::Opened => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Failed => Ok((S::CheckingChild, vec![])),
                E::Loaded => Ok((S::Connected, vec![])),
            },
        }
    }
    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "Connected",
                event: "Cut",
                to: "CheckingChild",
                terminal: false,
            },
            Transition {
                from: "CheckingChild",
                event: "Alive",
                to: "Reconnecting",
                terminal: false,
            },
            Transition {
                from: "CheckingChild",
                event: "Gone",
                to: "HarnessGone",
                terminal: true,
            },
            Transition {
                from: "Reconnecting",
                event: "Opened",
                to: "Resuming",
                terminal: false,
            },
            Transition {
                from: "Reconnecting",
                event: "Failed",
                to: "CheckingChild",
                terminal: false,
            },
            Transition {
                from: "Resuming",
                event: "Loaded",
                to: "Connected",
                terminal: false,
            },
            Transition {
                from: "Resuming",
                event: "Failed",
                to: "CheckingChild",
                terminal: false,
            },
            Transition {
                from: "Resuming",
                event: "Gone",
                to: "HarnessGone",
                terminal: true,
            },
            Transition {
                from: "Reconnecting",
                event: "Gone",
                to: "HarnessGone",
                terminal: true,
            },
        ]
    }
}
impl LinkState {
    pub(crate) fn advance(&mut self, event: LinkEvent) -> bool {
        if let Ok((next, _)) = CodexReconnectMachine::transition(self, event) {
            *self = next;
            true
        } else {
            false
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestState {
    Pending,
    Answered,
    RefusalDispatched,
    ResolvedElsewhere,
    Unattributable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestEvent {
    Answer,
    Refuse,
    Other,
    Mismatch,
}
impl StateTag for RequestState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Answered => "Answered",
            Self::RefusalDispatched => "RefusalDispatched",
            Self::ResolvedElsewhere => "ResolvedElsewhere",
            Self::Unattributable => "Unattributable",
        }
    }
    fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Answered
                | Self::RefusalDispatched
                | Self::ResolvedElsewhere
                | Self::Unattributable
        )
    }
}
impl EventTag for RequestEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Answer => "Answer",
            Self::Refuse => "Refuse",
            Self::Other => "Other",
            Self::Mismatch => "Mismatch",
        }
    }
}
pub struct PendingServerRequestMachine;
impl StateMachine for PendingServerRequestMachine {
    type State = RequestState;
    type Event = RequestEvent;
    type Effect = ();
    type Error = InvalidMove;
    fn transition(state: &RequestState, event: RequestEvent) -> StateMachineResult<Self> {
        use RequestEvent as E;
        use RequestState as S;
        match (*state, event) {
            (S::Pending, e) => match e {
                E::Answer => Ok((S::Answered, vec![])),
                E::Refuse => Ok((S::RefusalDispatched, vec![])),
                E::Other => Ok((S::ResolvedElsewhere, vec![])),
                E::Mismatch => Ok((S::Unattributable, vec![])),
            },
            (S::Answered, e) => match e {
                E::Answer => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Refuse => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Other => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Mismatch => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::RefusalDispatched, e) => match e {
                E::Answer => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Refuse => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Other => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Mismatch => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::ResolvedElsewhere, e) => match e {
                E::Answer => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Refuse => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Other => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Mismatch => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::Unattributable, e) => match e {
                E::Answer => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Refuse => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Other => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Mismatch => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
        }
    }
    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "Pending",
                event: "Answer",
                to: "Answered",
                terminal: true,
            },
            Transition {
                from: "Pending",
                event: "Refuse",
                to: "RefusalDispatched",
                terminal: true,
            },
            Transition {
                from: "Pending",
                event: "Other",
                to: "ResolvedElsewhere",
                terminal: true,
            },
            Transition {
                from: "Pending",
                event: "Mismatch",
                to: "Unattributable",
                terminal: true,
            },
        ]
    }
}
impl RequestState {
    pub(crate) fn advance(&mut self, event: RequestEvent) -> bool {
        if let Ok((next, _)) = PendingServerRequestMachine::transition(self, event) {
            *self = next;
            true
        } else {
            false
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnState {
    Idle,
    RouterTurn,
    PairedClientTurn,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEvent {
    Ours,
    Other,
    End,
}
impl StateTag for TurnState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::RouterTurn => "RouterTurn",
            Self::PairedClientTurn => "PairedClientTurn",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}
impl EventTag for TurnEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Ours => "Ours",
            Self::Other => "Other",
            Self::End => "End",
        }
    }
}
pub struct PairedClientTurnMachine;
impl StateMachine for PairedClientTurnMachine {
    type State = TurnState;
    type Event = TurnEvent;
    type Effect = ();
    type Error = InvalidMove;
    fn transition(state: &TurnState, event: TurnEvent) -> StateMachineResult<Self> {
        use TurnEvent as E;
        use TurnState as S;
        match (*state, event) {
            (S::Idle, e) => match e {
                E::Ours => Ok((S::RouterTurn, vec![])),
                E::Other => Ok((S::PairedClientTurn, vec![])),
                E::End => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
            },
            (S::RouterTurn, e) => match e {
                E::Ours => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Other => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::End => Ok((S::Idle, vec![])),
            },
            (S::PairedClientTurn, e) => match e {
                E::Ours => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::Other => Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                }),
                E::End => Ok((S::Idle, vec![])),
            },
        }
    }
    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "Idle",
                event: "Ours",
                to: "RouterTurn",
                terminal: false,
            },
            Transition {
                from: "Idle",
                event: "Other",
                to: "PairedClientTurn",
                terminal: false,
            },
            Transition {
                from: "RouterTurn",
                event: "End",
                to: "Idle",
                terminal: false,
            },
            Transition {
                from: "PairedClientTurn",
                event: "End",
                to: "Idle",
                terminal: false,
            },
        ]
    }
}
impl TurnState {
    pub(crate) fn advance(&mut self, event: TurnEvent) -> bool {
        if let Ok((next, _)) = PairedClientTurnMachine::transition(self, event) {
            *self = next;
            true
        } else {
            false
        }
    }
}
