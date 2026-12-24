use crate::edge;
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_account_contracts::{ExhaustionEpisodeId, ExhaustionEpisodeStateTag as Tag};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExhaustionEpisode {
    pub episode_id: ExhaustionEpisodeId,
    pub opened_at_ms: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExhaustionEpisodeState {
    #[default]
    Available,
    Opening(ExhaustionEpisode),
    RetryOpening(ExhaustionEpisode),
    Exhausted(ExhaustionEpisode),
    ClosingFromExhausted(ExhaustionEpisode),
    ClosingFromRetry(ExhaustionEpisode),
}

impl ExhaustionEpisodeState {
    pub fn tag(&self) -> Tag {
        match self {
            Self::Available => Tag::Available,
            Self::Opening(_) => Tag::Opening,
            Self::RetryOpening(_) => Tag::RetryOpening,
            Self::Exhausted(_) => Tag::Exhausted,
            Self::ClosingFromExhausted(_) | Self::ClosingFromRetry(_) => Tag::Closing,
        }
    }
}
impl StateTag for ExhaustionEpisodeState {
    fn state_tag(&self) -> &'static str {
        match self.tag() {
            Tag::Available => "available",
            Tag::Opening => "opening",
            Tag::RetryOpening => "retry_opening",
            Tag::Exhausted => "exhausted",
            Tag::Closing => "closing",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExhaustionEpisodeEvent {
    BeginOpen(ExhaustionEpisode),
    ConfirmOpen,
    AbortOpen,
    BeginClose { episode_id: ExhaustionEpisodeId },
    ConfirmClose,
    AbortClose,
}

impl EventTag for ExhaustionEpisodeEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::BeginOpen(_) => "begin_open",
            Self::ConfirmOpen => "confirm_open",
            Self::AbortOpen => "abort_open",
            Self::BeginClose { .. } => "begin_close",
            Self::ConfirmClose => "confirm_close",
            Self::AbortClose => "abort_close",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExhaustionEpisodeRefusal {
    AlreadyBusy,
    EpisodeIdMismatch,
}
impl RefusalTag for ExhaustionEpisodeRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyBusy => "already_busy",
            Self::EpisodeIdMismatch => "episode_id_mismatch",
        }
    }
}
pub struct ExhaustionEpisodeMachine;

impl ExhaustionEpisodeMachine {
    /// An overlapping Switchboard notice already has a dispatcher. Only a new
    /// transition returns a state for the caller to reserve or settle.
    pub fn next_dispatch_state(
        state: &ExhaustionEpisodeState,
        event: ExhaustionEpisodeEvent,
    ) -> Result<Option<ExhaustionEpisodeState>, TransitionError<ExhaustionEpisodeRefusal>> {
        match Self::transition(state, event) {
            Ok((next, _)) => Ok(Some(next)),
            Err(TransitionError::Domain(ExhaustionEpisodeRefusal::AlreadyBusy)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl StateMachine for ExhaustionEpisodeMachine {
    type State = ExhaustionEpisodeState;
    type Event = ExhaustionEpisodeEvent;
    type Effect = ();
    type Error = ExhaustionEpisodeRefusal;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use ExhaustionEpisodeEvent as E;
        use ExhaustionEpisodeRefusal as R;
        use ExhaustionEpisodeState as S;
        let invalid = || TransitionError::NotAllowed {
            state: state.state_tag(),
            event: event.event_tag(),
        };
        let next = match event {
            E::BeginOpen(proposed) => match *state {
                S::Available => S::Opening(proposed),
                S::RetryOpening(original) => S::Opening(original),
                S::Exhausted(_) => return Err(invalid()),
                S::Opening(_) | S::ClosingFromRetry(_) | S::ClosingFromExhausted(_) => {
                    return Err(TransitionError::Domain(R::AlreadyBusy));
                }
            },
            E::BeginClose { episode_id } => match *state {
                S::Exhausted(ep) | S::RetryOpening(ep) if ep.episode_id != episode_id => {
                    return Err(TransitionError::Domain(R::EpisodeIdMismatch));
                }
                S::Exhausted(ep) => S::ClosingFromExhausted(ep),
                S::RetryOpening(ep) => S::ClosingFromRetry(ep),
                S::Available => return Err(invalid()),
                S::Opening(_) | S::ClosingFromRetry(_) | S::ClosingFromExhausted(_) => {
                    return Err(TransitionError::Domain(R::AlreadyBusy));
                }
            },
            E::ConfirmOpen | E::AbortOpen => {
                let S::Opening(ep) = *state else {
                    return Err(invalid());
                };
                if event == E::ConfirmOpen {
                    S::Exhausted(ep)
                } else {
                    S::RetryOpening(ep)
                }
            }
            E::ConfirmClose | E::AbortClose => {
                let restored = match *state {
                    S::ClosingFromExhausted(ep) => S::Exhausted(ep),
                    S::ClosingFromRetry(ep) => S::RetryOpening(ep),
                    S::Available | S::Opening(_) | S::RetryOpening(_) | S::Exhausted(_) => {
                        return Err(invalid());
                    }
                };
                if event == E::ConfirmClose {
                    S::Available
                } else {
                    restored
                }
            }
        };
        Ok((next, vec![]))
    }
    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("available", "begin_open", "opening"),
            edge("opening", "confirm_open", "exhausted"),
            edge("opening", "abort_open", "retry_opening"),
            edge("retry_opening", "begin_open", "opening"),
            edge("retry_opening", "begin_close", "closing"),
            edge("exhausted", "begin_close", "closing"),
            edge("closing", "confirm_close", "available"),
            edge("closing", "abort_close", "retry_opening"),
            edge("closing", "abort_close", "exhausted"),
        ];
        TABLE
    }
}
#[cfg(test)]
#[path = "exhaustion_episode_test.rs"]
mod tests;
