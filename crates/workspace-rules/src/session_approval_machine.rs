#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The lifecycle of one session approval (`initiative/D119`, owner decision
//! P1): a `session_admission` or `session_full_access` row in Central's
//! durable action approval envelope. The Mac owner approves or declines it,
//! the Mac withdraws nothing, the owner may withdraw it while pending, the
//! clock expires it, and the Mac uses an approved one exactly once. Pure: the
//! caller reads the row, decides whether it is due, and checks the approver.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::workspace_membership::{
    GovernanceEventAction, JoinRequestResolution, JoinRequestState,
};

/// Where an approval stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionApprovalStatus {
    Pending,
    /// The Mac owner approved it; `consumed` once the Mac used it.
    Approved {
        consumed: bool,
    },
    /// Declined, withdrawn or expired: it never allows anything.
    Closed {
        state: JoinRequestState,
        resolution: JoinRequestResolution,
    },
}

impl SessionApprovalStatus {
    /// The stored state column.
    #[must_use]
    pub const fn state(self) -> JoinRequestState {
        match self {
            Self::Pending => JoinRequestState::Pending,
            Self::Approved { .. } => JoinRequestState::Approved,
            Self::Closed { state, .. } => state,
        }
    }

    /// The stored resolution column.
    #[must_use]
    pub const fn resolution(self) -> Option<JoinRequestResolution> {
        match self {
            Self::Pending => None,
            Self::Approved { .. } => Some(JoinRequestResolution::ManagerApproved),
            Self::Closed { resolution, .. } => Some(resolution),
        }
    }
}

/// The Mac owner's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionApprovalDecision {
    Approve,
    Decline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionApprovalEvent {
    Decide(SessionApprovalDecision),
    /// The Mac owner withdrew it before deciding.
    Withdraw,
    /// Central's clock reached `expires_at` while pending.
    Expire,
    /// The Mac used it.
    Consume,
}

/// Why the machine refused an event. Every refusal changes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionApprovalRefusal {
    /// Deciding, withdrawing or expiring an approval no longer pending.
    AlreadyTerminal,
    /// Using an approval that is pending, declined, withdrawn or expired.
    NotApproved,
    /// Using an approval a second time.
    AlreadyConsumed,
}

impl StateTag for SessionApprovalStatus {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Approved { consumed: true } => "consumed",
            Self::Pending | Self::Approved { consumed: false } | Self::Closed { .. } => {
                self.state().as_stored()
            }
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Approved { consumed: true } | Self::Closed { .. }
        )
    }
}

impl EventTag for SessionApprovalEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Decide(SessionApprovalDecision::Approve) => "approve",
            Self::Decide(SessionApprovalDecision::Decline) => "decline",
            Self::Withdraw => "withdraw",
            Self::Expire => "expire",
            Self::Consume => "consume",
        }
    }
}

impl RefusalTag for SessionApprovalRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyTerminal => "alreadyTerminal",
            Self::NotApproved => "notApproved",
            Self::AlreadyConsumed => "alreadyConsumed",
        }
    }
}

/// The session approval machine.
pub struct SessionApprovalMachine;

impl SessionApprovalMachine {
    /// Apply one event, returning the next status and its audit action.
    pub fn apply(
        status: SessionApprovalStatus,
        event: SessionApprovalEvent,
    ) -> Result<(SessionApprovalStatus, GovernanceEventAction), SessionApprovalRefusal> {
        match <Self as StateMachine>::transition(&status, event) {
            Ok((next, mut effects)) => effects
                .pop()
                .map(|action| (next, action))
                .ok_or(SessionApprovalRefusal::AlreadyTerminal),
            Err(TransitionError::Domain(refusal)) => Err(refusal),
            Err(TransitionError::NotAllowed { .. } | TransitionError::Stale) => {
                Err(SessionApprovalRefusal::AlreadyTerminal)
            }
        }
    }
}

fn moved(
    next: SessionApprovalStatus,
    action: GovernanceEventAction,
) -> StateMachineResult<SessionApprovalMachine> {
    Ok((next, vec![action]))
}

fn refused(refusal: SessionApprovalRefusal) -> StateMachineResult<SessionApprovalMachine> {
    Err(TransitionError::Domain(refusal))
}

impl StateMachine for SessionApprovalMachine {
    type State = SessionApprovalStatus;
    type Event = SessionApprovalEvent;
    type Effect = GovernanceEventAction;
    type Error = SessionApprovalRefusal;

    fn transition(
        status: &SessionApprovalStatus,
        event: SessionApprovalEvent,
    ) -> StateMachineResult<Self> {
        use GovernanceEventAction as Action;
        use JoinRequestResolution as Reason;
        use JoinRequestState as State;
        use SessionApprovalStatus as Status;
        let closed = |state, resolution| Status::Closed { state, resolution };
        match (*status, event) {
            (Status::Pending, SessionApprovalEvent::Decide(SessionApprovalDecision::Approve)) => {
                moved(
                    Status::Approved { consumed: false },
                    Action::SessionApprovalApproved,
                )
            }
            (Status::Pending, SessionApprovalEvent::Decide(SessionApprovalDecision::Decline)) => {
                moved(
                    closed(State::Declined, Reason::ManagerDeclined),
                    Action::SessionApprovalDeclined,
                )
            }
            (Status::Pending, SessionApprovalEvent::Withdraw) => moved(
                closed(State::Withdrawn, Reason::RequesterWithdrew),
                Action::SessionApprovalWithdrawn,
            ),
            (Status::Pending, SessionApprovalEvent::Expire) => moved(
                closed(State::Expired, Reason::Expired),
                Action::SessionApprovalExpired,
            ),
            (Status::Approved { consumed: false }, SessionApprovalEvent::Consume) => moved(
                Status::Approved { consumed: true },
                Action::SessionApprovalConsumed,
            ),
            (Status::Approved { consumed: true }, SessionApprovalEvent::Consume) => {
                refused(SessionApprovalRefusal::AlreadyConsumed)
            }
            (Status::Pending | Status::Closed { .. }, SessionApprovalEvent::Consume) => {
                refused(SessionApprovalRefusal::NotApproved)
            }
            (
                Status::Approved { .. } | Status::Closed { .. },
                SessionApprovalEvent::Decide(_)
                | SessionApprovalEvent::Withdraw
                | SessionApprovalEvent::Expire,
            ) => refused(SessionApprovalRefusal::AlreadyTerminal),
        }
    }

    fn transitions() -> &'static [Transition] {
        const fn step(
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
        const TABLE: &[Transition] = &[
            step("pending", "approve", "approved", false),
            step("pending", "decline", "declined", true),
            step("pending", "withdraw", "withdrawn", true),
            step("pending", "expire", "expired", true),
            step("approved", "consume", "consumed", true),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "session_approval_machine_test.rs"]
mod tests;
