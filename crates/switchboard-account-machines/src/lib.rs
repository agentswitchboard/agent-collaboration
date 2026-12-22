//! One reducer per profile or projection. Callers sample their injected clock into events.
#![deny(clippy::wildcard_enum_match_arm)]

mod health_selector_machine;
mod onboarding_machine;
mod projection_machine;
mod quota_merge;
mod runtime_lifecycle_machine;
mod selection;

pub use health_selector_machine::*;
pub use onboarding_machine::*;
pub use projection_machine::*;
pub use quota_merge::*;
pub use runtime_lifecycle_machine::*;
pub use selection::*;

use state_machine_core::{EventTag, RefusalTag, StateTag, Transition, TransitionError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountRefusal {
    RestartBackoff,
    EpochExhausted,
    SessionsRemain,
    ConflictingRevision,
}

impl RefusalTag for AccountRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::RestartBackoff => "restart_backoff",
            Self::EpochExhausted => "epoch_exhausted",
            Self::SessionsRemain => "sessions_remain",
            Self::ConflictingRevision => "conflicting_revision",
        }
    }
}

fn not_allowed(state: &impl StateTag, event: &impl EventTag) -> TransitionError<AccountRefusal> {
    TransitionError::NotAllowed {
        state: state.state_tag(),
        event: event.event_tag(),
    }
}

const fn edge(from: &'static str, event: &'static str, to: &'static str) -> Transition {
    Transition {
        from,
        event,
        to,
        terminal: false,
    }
}

const fn finish(from: &'static str, event: &'static str, to: &'static str) -> Transition {
    Transition {
        from,
        event,
        to,
        terminal: true,
    }
}

#[cfg(test)]
mod test_support;
