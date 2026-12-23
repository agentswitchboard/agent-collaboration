use crate::{AccountRefusal, edge, finish, not_allowed};
use state_machine_core::{
    EventTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_account_contracts::LeaseId;
use workspace_ids::ApprovalRequestId;

pub struct VaultLeaseLifecycleMachine;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultLeaseState {
    Unconfigured,
    AwaitingApproval {
        approval_request_id: ApprovalRequestId,
        expires_at_ms: i64,
    },
    Active {
        lease_id: LeaseId,
        renew_at_ms: i64,
        expires_at_ms: i64,
    },
    Renewing {
        lease_id: LeaseId,
        expires_at_ms: i64,
    },
    Expired,
    Revoked,
}

impl StateTag for VaultLeaseState {
    fn state_tag(&self) -> &'static str {
        match self {
            VaultLeaseState::Unconfigured => "unconfigured",
            VaultLeaseState::AwaitingApproval { .. } => "awaiting_approval",
            VaultLeaseState::Active { .. } => "active",
            VaultLeaseState::Renewing { .. } => "renewing",
            VaultLeaseState::Expired => "expired",
            VaultLeaseState::Revoked => "revoked",
        }
    }
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Revoked)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultLeaseEvent {
    pub now_ms: i64,
    pub action: VaultLeaseAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultLeaseAction {
    RequestApproval {
        approval_request_id: ApprovalRequestId,
        expires_at_ms: i64,
    },
    ApprovalDenied {
        approval_request_id: ApprovalRequestId,
    },
    Activate {
        approval_request_id: Option<ApprovalRequestId>,
        lease_id: LeaseId,
        renew_at_ms: i64,
        expires_at_ms: i64,
    },
    CheckDeadline,
    BeginRenewal {
        lease_id: LeaseId,
    },
    RenewalSucceeded {
        old_lease_id: LeaseId,
        new_lease_id: LeaseId,
        renew_at_ms: i64,
        expires_at_ms: i64,
    },
    RenewalFailed {
        lease_id: LeaseId,
    },
    Revoke,
}

impl EventTag for VaultLeaseEvent {
    fn event_tag(&self) -> &'static str {
        match self.action {
            VaultLeaseAction::RequestApproval { .. } => "request_approval",
            VaultLeaseAction::ApprovalDenied { .. } => "approval_denied",
            VaultLeaseAction::Activate { .. } => "activate",
            VaultLeaseAction::CheckDeadline => "check_deadline",
            VaultLeaseAction::BeginRenewal { .. } => "begin_renewal",
            VaultLeaseAction::RenewalSucceeded { .. } => "renewal_succeeded",
            VaultLeaseAction::RenewalFailed { .. } => "renewal_failed",
            VaultLeaseAction::Revoke => "revoke",
        }
    }
}

fn granted_lease(
    lease_id: LeaseId,
    renew_at_ms: i64,
    expires_at_ms: i64,
    now_ms: i64,
    prior_deadline: Option<i64>,
) -> Result<VaultLeaseState, TransitionError<AccountRefusal>> {
    if renew_at_ms > expires_at_ms {
        return Err(TransitionError::Domain(AccountRefusal::InvalidLeaseWindow));
    }
    Ok(
        if now_ms >= expires_at_ms || prior_deadline.is_some_and(|deadline| now_ms >= deadline) {
            VaultLeaseState::Expired
        } else if now_ms >= renew_at_ms {
            VaultLeaseState::Renewing {
                lease_id,
                expires_at_ms,
            }
        } else {
            VaultLeaseState::Active {
                lease_id,
                renew_at_ms,
                expires_at_ms,
            }
        },
    )
}

impl StateMachine for VaultLeaseLifecycleMachine {
    type State = VaultLeaseState;
    type Event = VaultLeaseEvent;
    type Effect = ();
    type Error = AccountRefusal;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use VaultLeaseAction as A;
        use VaultLeaseState as S;
        let refused = || not_allowed(state, &event);
        let now = event.now_ms;
        let next = match state {
            S::Revoked => return Err(TransitionError::Stale),
            S::Unconfigured | S::Expired => match &event.action {
                A::RequestApproval {
                    approval_request_id,
                    expires_at_ms,
                } => {
                    if now >= *expires_at_ms {
                        S::Expired
                    } else {
                        S::AwaitingApproval {
                            approval_request_id: approval_request_id.clone(),
                            expires_at_ms: *expires_at_ms,
                        }
                    }
                }
                A::Activate {
                    approval_request_id: None,
                    lease_id,
                    renew_at_ms,
                    expires_at_ms,
                } => granted_lease(*lease_id, *renew_at_ms, *expires_at_ms, now, None)?,
                A::Activate {
                    approval_request_id: Some(_),
                    ..
                }
                | A::ApprovalDenied { .. }
                | A::CheckDeadline
                | A::BeginRenewal { .. }
                | A::RenewalSucceeded { .. }
                | A::RenewalFailed { .. } => return Err(refused()),
                A::Revoke => S::Revoked,
            },
            S::AwaitingApproval {
                approval_request_id: expected,
                expires_at_ms: deadline,
            } => match &event.action {
                A::ApprovalDenied {
                    approval_request_id,
                } => {
                    if approval_request_id != expected {
                        return Err(TransitionError::Stale);
                    }
                    if now >= *deadline {
                        S::Expired
                    } else {
                        S::Unconfigured
                    }
                }
                A::Activate {
                    approval_request_id: Some(id),
                    lease_id,
                    renew_at_ms,
                    expires_at_ms,
                } => {
                    if id != expected {
                        return Err(TransitionError::Stale);
                    }
                    granted_lease(
                        *lease_id,
                        *renew_at_ms,
                        *expires_at_ms,
                        now,
                        Some(*deadline),
                    )?
                }
                A::CheckDeadline if now >= *deadline => S::Expired,
                A::Revoke => S::Revoked,
                A::Activate {
                    approval_request_id: None,
                    ..
                }
                | A::RequestApproval { .. }
                | A::CheckDeadline
                | A::BeginRenewal { .. }
                | A::RenewalSucceeded { .. }
                | A::RenewalFailed { .. } => return Err(refused()),
            },
            S::Active {
                lease_id,
                renew_at_ms,
                expires_at_ms,
            } => match event.action {
                A::BeginRenewal { lease_id: id } if id != *lease_id => {
                    return Err(TransitionError::Stale);
                }
                A::BeginRenewal { .. } | A::CheckDeadline if now >= *expires_at_ms => S::Expired,
                A::CheckDeadline if now < *renew_at_ms => return Err(refused()),
                A::BeginRenewal { .. } | A::CheckDeadline => S::Renewing {
                    lease_id: *lease_id,
                    expires_at_ms: *expires_at_ms,
                },
                A::Revoke => S::Revoked,
                A::RequestApproval { .. }
                | A::Activate { .. }
                | A::ApprovalDenied { .. }
                | A::RenewalSucceeded { .. }
                | A::RenewalFailed { .. } => return Err(refused()),
            },
            S::Renewing {
                lease_id,
                expires_at_ms: deadline,
            } => match event.action {
                A::RenewalSucceeded {
                    old_lease_id,
                    new_lease_id,
                    renew_at_ms,
                    expires_at_ms,
                } => {
                    if old_lease_id != *lease_id {
                        return Err(TransitionError::Stale);
                    }
                    granted_lease(
                        new_lease_id,
                        renew_at_ms,
                        expires_at_ms,
                        now,
                        Some(*deadline),
                    )?
                }
                A::RenewalFailed { lease_id: id } => {
                    if id != *lease_id {
                        return Err(TransitionError::Stale);
                    }
                    S::Expired
                }
                A::CheckDeadline if now >= *deadline => S::Expired,
                A::Revoke => S::Revoked,
                A::CheckDeadline
                | A::BeginRenewal { .. }
                | A::RequestApproval { .. }
                | A::Activate { .. }
                | A::ApprovalDenied { .. } => return Err(refused()),
            },
        };
        Ok((next, vec![]))
    }

    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("unconfigured", "request_approval", "awaiting_approval"),
            edge("unconfigured", "request_approval", "expired"),
            edge("unconfigured", "activate", "active"),
            edge("unconfigured", "activate", "renewing"),
            edge("unconfigured", "activate", "expired"),
            edge("expired", "request_approval", "awaiting_approval"),
            edge("expired", "request_approval", "expired"),
            edge("expired", "activate", "active"),
            edge("expired", "activate", "renewing"),
            edge("expired", "activate", "expired"),
            finish("unconfigured", "revoke", "revoked"),
            finish("expired", "revoke", "revoked"),
            edge("awaiting_approval", "approval_denied", "unconfigured"),
            edge("awaiting_approval", "approval_denied", "expired"),
            edge("awaiting_approval", "activate", "active"),
            edge("awaiting_approval", "activate", "renewing"),
            edge("awaiting_approval", "activate", "expired"),
            edge("awaiting_approval", "check_deadline", "expired"),
            finish("awaiting_approval", "revoke", "revoked"),
            edge("active", "begin_renewal", "renewing"),
            edge("active", "begin_renewal", "expired"),
            edge("active", "check_deadline", "renewing"),
            edge("active", "check_deadline", "expired"),
            finish("active", "revoke", "revoked"),
            edge("renewing", "renewal_succeeded", "active"),
            edge("renewing", "renewal_succeeded", "renewing"),
            edge("renewing", "renewal_succeeded", "expired"),
            edge("renewing", "renewal_failed", "expired"),
            edge("renewing", "check_deadline", "expired"),
            finish("renewing", "revoke", "revoked"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "vault_lease_machine_test.rs"]
mod tests;
