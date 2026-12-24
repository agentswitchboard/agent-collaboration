use crate::{AccountRefusal, edge, finish, not_allowed};
use state_machine_core::{
    EventTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_account_contracts::CeremonyId;

pub struct OnboardingCeremonyMachine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CeremonyState {
    Idle,
    AwaitingUserAction {
        ceremony_id: CeremonyId,
        expires_at_ms: i64,
    },
    Verifying {
        ceremony_id: CeremonyId,
        expires_at_ms: i64,
    },
    Saving {
        ceremony_id: CeremonyId,
    },
    Completed,
    Failed,
    Cancelled,
    Expired,
}

impl StateTag for CeremonyState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::AwaitingUserAction { .. } => "awaiting",
            Self::Verifying { .. } => "verifying",
            Self::Saving { .. } => "saving",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }
    fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Expired
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CeremonyEvent {
    pub ceremony_id: CeremonyId,
    pub now_ms: i64,
    pub action: CeremonyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CeremonyAction {
    Start { expires_at_ms: i64 },
    Submit,
    Verified,
    Saved,
    Fail,
    Cancel,
    CheckDeadline,
}

impl EventTag for CeremonyEvent {
    fn event_tag(&self) -> &'static str {
        match self.action {
            CeremonyAction::Start { .. } => "start",
            CeremonyAction::Submit => "submit",
            CeremonyAction::Saved => "saved",
            CeremonyAction::Verified => "verified",
            CeremonyAction::Fail => "fail",
            CeremonyAction::Cancel => "cancel",
            CeremonyAction::CheckDeadline => "deadline",
        }
    }
}

impl StateMachine for OnboardingCeremonyMachine {
    type State = CeremonyState;
    type Event = CeremonyEvent;
    type Error = AccountRefusal;
    type Effect = ();

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use CeremonyAction as A;
        use CeremonyState as S;
        let refused = || not_allowed(state, &event);
        let next = match *state {
            S::Completed | S::Failed | S::Cancelled | S::Expired => {
                return Err(TransitionError::Stale);
            }
            S::Idle => match event.action {
                A::Start { expires_at_ms } => {
                    if event.now_ms >= expires_at_ms {
                        S::Expired
                    } else {
                        S::AwaitingUserAction {
                            ceremony_id: event.ceremony_id,
                            expires_at_ms,
                        }
                    }
                }
                A::Submit | A::Verified | A::Saved | A::Fail | A::Cancel | A::CheckDeadline => {
                    return Err(refused());
                }
            },
            S::Saving { ceremony_id } => {
                if ceremony_id != event.ceremony_id {
                    return Err(TransitionError::Stale);
                }
                match event.action {
                    A::Saved => S::Completed,
                    A::Fail => S::Failed,
                    A::Submit | A::Verified | A::Start { .. } | A::Cancel | A::CheckDeadline => {
                        return Err(refused());
                    }
                }
            }
            S::AwaitingUserAction {
                ceremony_id,
                expires_at_ms,
            }
            | S::Verifying {
                ceremony_id,
                expires_at_ms,
            } => {
                if matches!(event.action, A::Start { .. } | A::Saved) {
                    return Err(refused());
                }
                if event.ceremony_id != ceremony_id {
                    return Err(TransitionError::Stale);
                }
                if event.now_ms >= expires_at_ms {
                    S::Expired
                } else {
                    match event.action {
                        A::Submit if matches!(state, S::AwaitingUserAction { .. }) => {
                            S::Verifying {
                                ceremony_id,
                                expires_at_ms,
                            }
                        }
                        A::Verified if matches!(state, S::Verifying { .. }) => {
                            S::Saving { ceremony_id }
                        }
                        A::Fail => S::Failed,
                        A::Cancel => S::Cancelled,
                        A::CheckDeadline | A::Start { .. } | A::Submit | A::Verified | A::Saved => {
                            return Err(refused());
                        }
                    }
                }
            }
        };
        Ok((next, vec![]))
    }

    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("idle", "start", "awaiting"),
            finish("idle", "start", "expired"),
            edge("awaiting", "submit", "verifying"),
            edge("verifying", "verified", "saving"),
            finish("saving", "saved", "completed"),
            finish("saving", "fail", "failed"),
            finish("awaiting", "fail", "failed"),
            finish("verifying", "fail", "failed"),
            finish("awaiting", "cancel", "cancelled"),
            finish("verifying", "cancel", "cancelled"),
            finish("awaiting", "deadline", "expired"),
            finish("verifying", "deadline", "expired"),
            finish("awaiting", "submit", "expired"),
            finish("verifying", "submit", "expired"),
            finish("awaiting", "verified", "expired"),
            finish("verifying", "verified", "expired"),
            finish("awaiting", "fail", "expired"),
            finish("verifying", "fail", "expired"),
            finish("awaiting", "cancel", "expired"),
            finish("verifying", "cancel", "expired"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "onboarding_machine_test.rs"]
mod tests;
