use crate::{
    AccountHealthEffect, AccountRefusal, edge, merge_quota_health, selection::summary_block,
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
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthEvent {
    Observe {
        quota: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
    },
}

impl EventTag for HealthEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Observe { .. } => "observe",
        }
    }
}

impl StateMachine for AccountHealthAndSelectionMachine {
    type State = AccountHealth;
    type Event = HealthEvent;
    type Error = AccountRefusal;
    type Effect = AccountHealthEffect;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        Self::observe(state, event).ok_or(TransitionError::Stale)
    }
    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("unknown", "observe", "healthy"),
            edge("unknown", "observe", "degraded"),
            edge("unknown", "observe", "blocked"),
            edge("healthy", "observe", "healthy"),
            edge("healthy", "observe", "degraded"),
            edge("healthy", "observe", "blocked"),
            edge("degraded", "observe", "healthy"),
            edge("degraded", "observe", "degraded"),
            edge("degraded", "observe", "blocked"),
            edge("blocked", "observe", "healthy"),
            edge("blocked", "observe", "degraded"),
            edge("blocked", "observe", "blocked"),
        ];
        TABLE
    }
}

impl AccountHealthAndSelectionMachine {
    /// Returns None for older samples, before persistence or hook dispatch.
    pub fn observe(
        state: &AccountHealth,
        event: HealthEvent,
    ) -> Option<(AccountHealth, Vec<AccountHealthEffect>)> {
        let HealthEvent::Observe { quota, kind } = event;
        if state
            .quota
            .as_ref()
            .is_some_and(|prior| quota.observed_at_ms < prior.observed_at_ms)
        {
            return None;
        }
        let (merged, effects) = merge_quota_health(state.quota.as_ref(), &quota, kind);
        let state = if summary_block(&merged).is_some() {
            HealthState::Blocked
        } else if merged.buckets.values().any(|b| b.exhausted())
            || merged.ordinary_usage_allowed.is_none()
            || merged.spend_control_reached.is_none()
        {
            HealthState::Degraded
        } else {
            HealthState::Healthy
        };
        Some((
            AccountHealth {
                state,
                quota: Some(merged),
            },
            effects,
        ))
    }
}

#[cfg(test)]
#[path = "health_selector_machine_test.rs"]
mod tests;
