//! One work-log entry's lifecycle: it stands until a later entry of its project supersedes it.
//!
//! Superseding is the only move, and it happens once. An owner decision may be superseded only
//! by another owner decision, so the event carries the category of the entry superseding it.
#![deny(clippy::wildcard_enum_match_arm)]
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::{WorkLogCategory, WorkLogStanding};

/// Where the entry stands, with what a supersede has to know about it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkLogEntryState {
    Current { category: WorkLogCategory },
    Superseded,
}

impl WorkLogEntryState {
    /// The machine state of a stored entry.
    pub(crate) const fn of(category: WorkLogCategory, standing: &WorkLogStanding) -> Self {
        match standing {
            WorkLogStanding::Current {} => Self::Current { category },
            WorkLogStanding::Superseded { .. } => Self::Superseded,
        }
    }
}

impl StateTag for WorkLogEntryState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Current { .. } => "current",
            Self::Superseded => "superseded",
        }
    }

    fn is_terminal(&self) -> bool {
        match self {
            Self::Current { .. } => false,
            Self::Superseded => true,
        }
    }
}

/// A new entry supersedes this one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkLogEntryEvent {
    SupersededBy { category: WorkLogCategory },
}

impl EventTag for WorkLogEntryEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::SupersededBy { .. } => "supersededBy",
        }
    }
}

/// Why an entry cannot be superseded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkLogEntryRefusal {
    /// Only an owner decision may supersede an owner decision.
    OwnerDecisionSupersededOnlyByOwner,
    /// It was superseded already; it is superseded once.
    AlreadySuperseded,
}

impl RefusalTag for WorkLogEntryRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::OwnerDecisionSupersededOnlyByOwner => "ownerDecisionSupersededOnlyByOwner",
            Self::AlreadySuperseded => "alreadySuperseded",
        }
    }
}

/// The one effect of a supersede: the stored entry is marked superseded by the new one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkLogEntryEffect {
    MarkSuperseded,
}

pub(crate) struct WorkLogEntryMachine;

impl StateMachine for WorkLogEntryMachine {
    type State = WorkLogEntryState;
    type Event = WorkLogEntryEvent;
    type Effect = WorkLogEntryEffect;
    type Error = WorkLogEntryRefusal;

    fn transition(state: &WorkLogEntryState, event: WorkLogEntryEvent) -> StateMachineResult<Self> {
        use WorkLogCategory::{DecisionAgent, DecisionOwner, Log};
        use WorkLogEntryEvent::SupersededBy;
        use WorkLogEntryState::{Current, Superseded};
        let superseded = || {
            Ok((
                WorkLogEntryState::Superseded,
                vec![WorkLogEntryEffect::MarkSuperseded],
            ))
        };
        match (*state, event) {
            (
                Current {
                    category: DecisionOwner,
                },
                SupersededBy {
                    category: DecisionOwner,
                },
            )
            | (
                Current {
                    category: DecisionAgent | Log,
                },
                SupersededBy { .. },
            ) => superseded(),
            (
                Current {
                    category: DecisionOwner,
                },
                SupersededBy {
                    category: DecisionAgent | Log,
                },
            ) => Err(TransitionError::Domain(
                WorkLogEntryRefusal::OwnerDecisionSupersededOnlyByOwner,
            )),
            (Superseded, SupersededBy { .. }) => Err(TransitionError::Domain(
                WorkLogEntryRefusal::AlreadySuperseded,
            )),
        }
    }

    fn transitions() -> &'static [Transition] {
        &[Transition {
            from: "current",
            event: "supersededBy",
            to: "superseded",
            terminal: true,
        }]
    }
}

#[cfg(test)]
#[path = "work_log_entry_machine_test.rs"]
mod tests;
