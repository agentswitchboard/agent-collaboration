use crate::{
    AccountHealthEffect, AccountRefusal, edge, finish, merge_quota_health, not_allowed,
    selection::summary_block,
};
use state_machine_core::{
    EventTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_account_contracts::{ProfileQuotaHealth, QuotaUpdateKind};

pub struct AccountHealthAndSelectionMachine;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HealthState {
    #[default]
    Unknown,
    Healthy,
    Degraded,
    Blocked,
    Draining {
        active_sessions: u32,
    },
    Retired,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountHealth {
    pub state: HealthState,
    pub quota: Option<ProfileQuotaHealth>,
}

impl StateTag for AccountHealth {
    fn state_tag(&self) -> &'static str {
        match self.state {
            HealthState::Unknown => "unknown",
            HealthState::Healthy => "healthy",
            HealthState::Degraded => "degraded",
            HealthState::Blocked => "blocked",
            HealthState::Draining { .. } => "draining",
            HealthState::Retired => "retired",
        }
    }
    fn is_terminal(&self) -> bool {
        self.state == HealthState::Retired
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthEvent {
    Observe {
        quota: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
    },
    Drain {
        active_sessions: u32,
    },
    SessionEnded,
    RetireComplete,
}

impl EventTag for HealthEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Observe { .. } => "observe",
            Self::Drain { .. } => "drain",
            Self::SessionEnded => "session_ended",
            Self::RetireComplete => "retire",
        }
    }
}

impl StateMachine for AccountHealthAndSelectionMachine {
    type State = AccountHealth;
    type Event = HealthEvent;
    type Error = AccountRefusal;
    type Effect = AccountHealthEffect;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use HealthEvent as E;
        use HealthState as S;
        let next = match (&state.state, &event) {
            (
                S::Retired,
                E::Observe { .. } | E::Drain { .. } | E::SessionEnded | E::RetireComplete,
            ) => return Err(TransitionError::Stale),
            (
                S::Unknown | S::Healthy | S::Degraded | S::Blocked | S::Draining { .. },
                E::Observe { quota, kind },
            ) => {
                if state
                    .quota
                    .as_ref()
                    .is_some_and(|prior| quota.observed_at_ms < prior.observed_at_ms)
                {
                    return Err(TransitionError::Stale);
                }
                let (merged, effects) = merge_quota_health(state.quota.as_ref(), quota, *kind);
                let status = if let S::Draining { active_sessions } = state.state {
                    S::Draining { active_sessions }
                } else if summary_block(&merged).is_some() {
                    S::Blocked
                } else if merged.buckets.values().any(|bucket| bucket.exhausted())
                    || merged.ordinary_usage_allowed.is_none()
                    || merged.spend_control_reached.is_none()
                {
                    S::Degraded
                } else {
                    S::Healthy
                };
                return Ok((
                    AccountHealth {
                        state: status,
                        quota: Some(merged),
                    },
                    effects,
                ));
            }
            (S::Unknown | S::Healthy | S::Degraded | S::Blocked, E::Drain { active_sessions }) => {
                S::Draining {
                    active_sessions: *active_sessions,
                }
            }
            (S::Draining { active_sessions }, E::SessionEnded) if *active_sessions > 0 => {
                S::Draining {
                    active_sessions: active_sessions - 1,
                }
            }
            (S::Draining { active_sessions: 0 }, E::RetireComplete) => S::Retired,
            (S::Draining { .. }, E::RetireComplete) => {
                return Err(TransitionError::Domain(AccountRefusal::SessionsRemain));
            }
            (S::Draining { .. }, E::Drain { .. } | E::SessionEnded)
            | (
                S::Unknown | S::Healthy | S::Degraded | S::Blocked,
                E::SessionEnded | E::RetireComplete,
            ) => return Err(not_allowed(state, &event)),
        };
        Ok((
            AccountHealth {
                state: next,
                quota: state.quota.clone(),
            },
            vec![],
        ))
    }

    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("unknown", "observe", "healthy"),
            edge("unknown", "observe", "degraded"),
            edge("unknown", "observe", "blocked"),
            edge("unknown", "drain", "draining"),
            edge("healthy", "observe", "healthy"),
            edge("healthy", "observe", "degraded"),
            edge("healthy", "observe", "blocked"),
            edge("healthy", "drain", "draining"),
            edge("degraded", "observe", "healthy"),
            edge("degraded", "observe", "degraded"),
            edge("degraded", "observe", "blocked"),
            edge("degraded", "drain", "draining"),
            edge("blocked", "observe", "healthy"),
            edge("blocked", "observe", "degraded"),
            edge("blocked", "observe", "blocked"),
            edge("blocked", "drain", "draining"),
            edge("draining", "observe", "draining"),
            edge("draining", "session_ended", "draining"),
            finish("draining", "retire", "retired"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "health_selector_machine_test.rs"]
mod tests;
