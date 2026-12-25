//! One batch's writes and delivery. A confirmed write cannot be undone by a late
//! failure, a second stop, or loss of the reader.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{RecordingBehindReason, SessionLogEventRefusal};
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

/// Ordinal within one batch. Retrying keeps the batch and changes the attempt.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct SaveAttempt(u128);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveRefusal {
    Log(SessionLogEventRefusal),
    Unplaceable,
    SupersededBeforeIntake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GiveUpReason {
    SecondStop,
    WriterEnded,
    SaveDriverCrashed,
    SaveDriverCrashedOutcomeUnknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveEnd {
    Shown,
    SavedNotShown,
    Refused(SaveRefusal),
    GivenUp(GiveUpReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveState {
    Waiting {
        next: SaveAttempt,
        trouble: Option<RecordingBehindReason>,
    },
    Writing(SaveAttempt),
    Saved,
    Ended(SaveEnd),
}

impl Default for SaveState {
    fn default() -> Self {
        Self::Waiting {
            next: SaveAttempt(1),
            trouble: None,
        }
    }
}

impl SaveState {
    pub(crate) fn attempt(self) -> Option<SaveAttempt> {
        match self {
            Self::Waiting { next, .. } | Self::Writing(next) => Some(next),
            Self::Saved | Self::Ended(_) => None,
        }
    }
}

impl StateTag for SaveState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Waiting { .. } => "waiting",
            Self::Writing(_) => "writing",
            Self::Saved => "saved",
            Self::Ended(SaveEnd::Shown) => "shown",
            Self::Ended(SaveEnd::SavedNotShown) => "savedNotShown",
            Self::Ended(SaveEnd::Refused(_)) => "refused",
            Self::Ended(SaveEnd::GivenUp(_)) => "givenUp",
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(self, Self::Ended(_))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveEvent {
    Begin(SaveAttempt),
    Confirmed(SaveAttempt),
    FileTrouble(SaveAttempt, RecordingBehindReason),
    Refused(SaveAttempt, SaveRefusal),
    GiveUp(GiveUpReason),
    Shown,
    NotShown,
}

impl EventTag for SaveEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Begin(_) => "begin",
            Self::Confirmed(_) => "confirmed",
            Self::FileTrouble(_, _) => "fileTrouble",
            Self::Refused(_, _) => "refused",
            Self::GiveUp(_) => "giveUp",
            Self::Shown => "shown",
            Self::NotShown => "notShown",
        }
    }
}

pub(crate) struct SaveMachine;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum InvalidSave {}

impl RefusalTag for InvalidSave {
    fn refusal_tag(&self) -> &'static str {
        match *self {}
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
    edge("waiting", "begin", "writing", false),
    edge("writing", "confirmed", "saved", false),
    edge("writing", "fileTrouble", "waiting", false),
    edge("waiting", "refused", "refused", true),
    edge("writing", "refused", "refused", true),
    edge("waiting", "giveUp", "givenUp", true),
    edge("writing", "giveUp", "givenUp", true),
    edge("saved", "shown", "shown", true),
    edge("saved", "notShown", "savedNotShown", true),
];

impl StateMachine for SaveMachine {
    type State = SaveState;
    type Event = SaveEvent;
    type Effect = ();
    type Error = InvalidSave;

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn transition(state: &SaveState, event: SaveEvent) -> StateMachineResult<Self> {
        use SaveEvent as Event;
        use SaveState as State;

        let invalid = TransitionError::NotAllowed {
            state: state.state_tag(),
            event: event.event_tag(),
        };
        if let Event::Begin(attempt)
        | Event::Confirmed(attempt)
        | Event::FileTrouble(attempt, _)
        | Event::Refused(attempt, _) = event
        {
            let Some(expected) = state.attempt() else {
                return Err(TransitionError::Stale);
            };
            if attempt < expected {
                return Err(TransitionError::Stale);
            }
            if attempt > expected {
                return Err(invalid);
            }
        }

        let next = match (*state, event) {
            (State::Waiting { .. }, Event::Begin(attempt)) => State::Writing(attempt),
            (State::Writing(_), Event::Confirmed(_)) => State::Saved,
            (State::Writing(attempt), Event::FileTrouble(_, reason)) => State::Waiting {
                next: SaveAttempt(attempt.0 + 1),
                trouble: Some(reason),
            },
            (State::Waiting { .. } | State::Writing(_), Event::Refused(_, reason)) => {
                State::Ended(SaveEnd::Refused(reason))
            }
            (State::Waiting { .. } | State::Writing(_), Event::GiveUp(reason)) => {
                State::Ended(SaveEnd::GivenUp(reason))
            }
            (State::Saved, Event::Shown) => State::Ended(SaveEnd::Shown),
            (State::Saved, Event::NotShown) => State::Ended(SaveEnd::SavedNotShown),
            (
                State::Ended(_),
                Event::Begin(_)
                | Event::Confirmed(_)
                | Event::FileTrouble(_, _)
                | Event::Refused(_, _)
                | Event::GiveUp(_)
                | Event::Shown
                | Event::NotShown,
            ) => return Err(TransitionError::Stale),
            (State::Waiting { .. }, Event::Confirmed(_) | Event::FileTrouble(_, _))
            | (State::Writing(_), Event::Begin(_))
            | (State::Waiting { .. } | State::Writing(_), Event::Shown | Event::NotShown)
            | (
                State::Saved,
                Event::Begin(_)
                | Event::Confirmed(_)
                | Event::FileTrouble(_, _)
                | Event::Refused(_, _)
                | Event::GiveUp(_),
            ) => return Err(invalid),
        };
        Ok((next, Vec::new()))
    }
}

#[cfg(test)]
#[path = "save_machine_test.rs"]
mod tests;
