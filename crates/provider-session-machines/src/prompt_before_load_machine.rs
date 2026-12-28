//! A prompt that waits for its session to be loaded, up to the moment the session's owner has
//! it, as a pure machine.
//!
//! Until it is on record only a close can end it. Then exactly one of three takes it from
//! Waiting: a cancel, a close, or the handover to the owner. During the handover nobody else can
//! have it, and its answer says where a cancel belongs.

use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

/// Why the owner never had the prompt. Nothing was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptNotHandedOver {
    Cancelled,
    SessionClosed,
    /// The load or the handover was refused; the prompt's own failure says why.
    Refused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptBeforeLoad {
    /// In line, but not on record yet: its admission can fail, or find that another call with the
    /// same operation ID has the prompt. There is nothing to cancel.
    Joined,
    /// In line, during the load, or being prepared after it.
    Waiting,
    /// The owner has been asked to take it and has not answered.
    HandingOver,
    WithOwner,
    Ended(PromptNotHandedOver),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptBeforeLoadEvent {
    Admitted,
    Cancel,
    SessionClosed,
    HandOver,
    OwnerTook,
    Refused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptBeforeLoadRefusal {
    /// Ask again when its admission has ended.
    NotAdmitted,
    /// Ask again when the owner has answered.
    BeingHandedOver,
    /// What is asked belongs to the owner now.
    WithOwner,
    AlreadyEnded,
}

impl RefusalTag for PromptBeforeLoadRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::NotAdmitted => "not_admitted",
            Self::BeingHandedOver => "being_handed_over",
            Self::WithOwner => "with_owner",
            Self::AlreadyEnded => "already_ended",
        }
    }
}

impl StateTag for PromptBeforeLoad {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Joined => "joined",
            Self::Waiting => "waiting",
            Self::HandingOver => "handing_over",
            Self::WithOwner => "with_owner",
            Self::Ended(_) => "ended",
        }
    }

    fn is_terminal(&self) -> bool {
        match self {
            Self::Joined | Self::Waiting | Self::HandingOver => false,
            Self::WithOwner | Self::Ended(_) => true,
        }
    }
}

impl EventTag for PromptBeforeLoadEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Cancel => "cancel",
            Self::SessionClosed => "session_closed",
            Self::HandOver => "hand_over",
            Self::OwnerTook => "owner_took",
            Self::Refused => "refused",
        }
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

const TRANSITIONS: &[Transition] = &[
    edge("joined", "admitted", "waiting", false),
    edge("joined", "session_closed", "ended", true),
    edge("waiting", "cancel", "ended", true),
    edge("waiting", "session_closed", "ended", true),
    edge("waiting", "refused", "ended", true),
    edge("waiting", "hand_over", "handing_over", false),
    edge("handing_over", "owner_took", "with_owner", true),
    edge("handing_over", "refused", "ended", true),
];

pub struct PromptBeforeLoadMachine;

impl StateMachine for PromptBeforeLoadMachine {
    type State = PromptBeforeLoad;
    type Event = PromptBeforeLoadEvent;
    type Effect = ();
    type Error = PromptBeforeLoadRefusal;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use PromptBeforeLoad as S;
        use PromptBeforeLoadEvent as V;
        use PromptBeforeLoadRefusal as R;
        let to = |next| Ok((next, Vec::new()));
        match (*state, event) {
            (S::Joined, V::Admitted) => to(S::Waiting),
            (S::Joined, V::Cancel) => Err(TransitionError::Domain(R::NotAdmitted)),
            (S::Waiting, V::Cancel) => to(S::Ended(PromptNotHandedOver::Cancelled)),
            (S::Joined | S::Waiting, V::SessionClosed) => {
                to(S::Ended(PromptNotHandedOver::SessionClosed))
            }
            (S::Waiting, V::HandOver) => to(S::HandingOver),
            (S::HandingOver, V::OwnerTook) => to(S::WithOwner),
            (S::Waiting | S::HandingOver, V::Refused) => to(S::Ended(PromptNotHandedOver::Refused)),
            (S::HandingOver, V::Cancel) => Err(TransitionError::Domain(R::BeingHandedOver)),
            // The close goes to the owner too, and the owner ends what it has.
            (S::HandingOver, V::SessionClosed) => Err(TransitionError::Domain(R::BeingHandedOver)),
            (S::WithOwner, V::Cancel | V::SessionClosed) => {
                Err(TransitionError::Domain(R::WithOwner))
            }
            (
                S::Ended(_),
                V::Admitted
                | V::Cancel
                | V::SessionClosed
                | V::HandOver
                | V::OwnerTook
                | V::Refused,
            ) => Err(TransitionError::Domain(R::AlreadyEnded)),
            (S::Joined, V::HandOver | V::OwnerTook | V::Refused)
            | (S::Waiting, V::Admitted | V::OwnerTook)
            | (S::HandingOver, V::Admitted | V::HandOver)
            | (S::WithOwner, V::Admitted | V::HandOver | V::OwnerTook | V::Refused) => {
                Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                })
            }
        }
    }

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }
}

#[cfg(test)]
#[path = "prompt_before_load_machine_test.rs"]
mod tests;
