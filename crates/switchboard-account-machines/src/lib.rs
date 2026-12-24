//! Portable account reducers and balancing. The caller supplies every clock sample.
#![deny(clippy::wildcard_enum_match_arm)]

mod account_block;
mod burn_down;
mod exhaustion_episode;
mod health_selector_machine;
mod onboarding_machine;
mod projection_machine;
mod quota_merge;
mod reservation;
mod run_rate;
mod runtime_lifecycle_machine;
mod selection;
mod vault_lease_machine;
mod weighted_deficit;

pub use burn_down::*;
pub use exhaustion_episode::*;
pub use health_selector_machine::*;
pub use onboarding_machine::*;
pub use projection_machine::*;
pub use quota_merge::*;
pub use reservation::*;
pub use run_rate::*;
pub use runtime_lifecycle_machine::*;
pub use selection::*;
pub use vault_lease_machine::*;
pub use weighted_deficit::*;

use state_machine_core::{EventTag, RefusalTag, StateTag, Transition, TransitionError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountRefusal {
    RestartBackoff,
    EpochExhausted,
    ConflictingRevision,
    InvalidLeaseWindow,
}

impl RefusalTag for AccountRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::RestartBackoff => "restart_backoff",
            Self::EpochExhausted => "epoch_exhausted",
            Self::ConflictingRevision => "conflicting_revision",
            Self::InvalidLeaseWindow => "invalid_lease_window",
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
