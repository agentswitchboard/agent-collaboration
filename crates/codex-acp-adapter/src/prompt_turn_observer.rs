#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Turn-lifecycle observer and RAII owner for Router-prompted Codex turns (T-0286).
//!
//! [`ObservedPromptTurn`] guarantees that once `observe_turn_started` runs, every way out of
//! prompt execution — normal completion, cancel, backend retirement, callback write failure,
//! or dropped task — reports `observe_turn_ended` exactly once.

use session_event_model::{TurnLostReason, TurnOutcome};
use std::sync::Arc;

/// Outcome of a Router-prompted Codex turn, distinguishing Router-refused approvals from
/// caller cancellation (`CHANGE-4.md` §3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CodexPromptTurnOutcome {
    Turn(TurnOutcome),
    ApprovalUnavailable,
}

impl From<TurnOutcome> for CodexPromptTurnOutcome {
    fn from(outcome: TurnOutcome) -> Self {
        Self::Turn(outcome)
    }
}

/// Observed terminal outcome of a Codex prompt started through the Router (T-0286).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodexPromptTurnEnded {
    pub session_id: String,
    pub turn_id: String,
    pub outcome: CodexPromptTurnOutcome,
}

/// Non-blocking observer called when a Router-prompted Codex turn starts and once when it ends.
pub trait CodexPromptTurnObserver: Send + Sync + 'static {
    fn observe_turn_started(&self, _session_id: String, _turn_id: String) {}
    fn observe_turn_ended(&self, ended: CodexPromptTurnEnded);
}

/// Owns a started Codex prompt turn until an explicit terminal outcome is reported, reporting
/// `TurnLostReason::ProviderRetired` on drop if the prompt ends by any unobserved exit path.
pub(crate) struct ObservedPromptTurn {
    observer: Arc<dyn CodexPromptTurnObserver>,
    session_id: String,
    turn_id: String,
    ended: bool,
}

impl ObservedPromptTurn {
    pub(crate) fn start(
        observer: Arc<dyn CodexPromptTurnObserver>,
        session_id: String,
        turn_id: String,
    ) -> Self {
        observer.observe_turn_started(session_id.clone(), turn_id.clone());
        Self {
            observer,
            session_id,
            turn_id,
            ended: false,
        }
    }

    pub(crate) fn finish(&mut self, outcome: impl Into<CodexPromptTurnOutcome>) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.observer.observe_turn_ended(CodexPromptTurnEnded {
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            outcome: outcome.into(),
        });
    }
}

impl Drop for ObservedPromptTurn {
    fn drop(&mut self) {
        if !self.ended {
            self.finish(TurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            });
        }
    }
}
