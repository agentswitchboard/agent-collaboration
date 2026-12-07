#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The lifecycle of one Ask-to-Join request (`data-and-access-spec` DA-R3): a
//! `workspace_join` row in Central's durable action approval envelope
//! (`initiative/D119`). Pure: the caller reads the row, decides whether it is
//! due, and checks the requester's live standing against the pinned revisions.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::workspace_membership::{
    GovernanceEventAction, JoinRequestResolution, JoinRequestState,
};

/// Where a request stands and, once ended, why.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinRequestStatus {
    Pending,
    Ended {
        state: JoinRequestState,
        resolution: JoinRequestResolution,
    },
}

impl JoinRequestStatus {
    /// The stored state column.
    #[must_use]
    pub const fn state(self) -> JoinRequestState {
        match self {
            Self::Pending => JoinRequestState::Pending,
            Self::Ended { state, .. } => state,
        }
    }

    /// The stored resolution column.
    #[must_use]
    pub const fn resolution(self) -> Option<JoinRequestResolution> {
        match self {
            Self::Pending => None,
            Self::Ended { resolution, .. } => Some(resolution),
        }
    }
}

/// A Workspace Manager's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinDecision {
    Approve,
    Decline,
}

/// Why a request was closed without a decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SupersedeCause {
    /// The requester was added directly.
    DirectEnrollment,
    /// The workspace was archived.
    WorkspaceArchived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinRequestEvent {
    Withdraw,
    /// Central's clock reached `expires_at`.
    Expire,
    Decide {
        decision: JoinDecision,
        /// The requester's live org and person floors still match the
        /// revisions pinned at request time, and the person is active.
        requester_standing_unchanged: bool,
    },
    Supersede(SupersedeCause),
}

/// What the ended request writes besides its own row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinRequestEffect {
    pub governance_action: GovernanceEventAction,
    /// Enroll or reactivate the requester at the requested role.
    pub enroll_requester: bool,
}

/// Why the machine refused an event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinRequestRefusal {
    /// The request has already ended.
    AlreadyTerminal,
}

impl StateTag for JoinRequestStatus {
    fn state_tag(&self) -> &'static str {
        self.state().as_stored()
    }

    fn is_terminal(&self) -> bool {
        self.state().is_terminal()
    }
}

impl EventTag for JoinRequestEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Withdraw => "withdraw",
            Self::Expire => "expire",
            Self::Decide { .. } => "decide",
            Self::Supersede(_) => "supersede",
        }
    }
}

impl RefusalTag for JoinRequestRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyTerminal => "alreadyTerminal",
        }
    }
}

/// The join-request machine.
pub struct WorkspaceJoinRequestMachine;

impl WorkspaceJoinRequestMachine {
    /// Apply one event, flattening the machine's refusals.
    pub fn apply(
        status: JoinRequestStatus,
        event: JoinRequestEvent,
    ) -> Result<(JoinRequestStatus, JoinRequestEffect), JoinRequestRefusal> {
        match <Self as StateMachine>::transition(&status, event) {
            Ok((next, mut effects)) => effects
                .pop()
                .map(|effect| (next, effect))
                .ok_or(JoinRequestRefusal::AlreadyTerminal),
            Err(TransitionError::Domain(refusal)) => Err(refusal),
            Err(TransitionError::NotAllowed { .. } | TransitionError::Stale) => {
                Err(JoinRequestRefusal::AlreadyTerminal)
            }
        }
    }
}

fn ended(
    state: JoinRequestState,
    resolution: JoinRequestResolution,
    governance_action: GovernanceEventAction,
    enroll_requester: bool,
) -> StateMachineResult<WorkspaceJoinRequestMachine> {
    Ok((
        JoinRequestStatus::Ended { state, resolution },
        vec![JoinRequestEffect {
            governance_action,
            enroll_requester,
        }],
    ))
}

impl StateMachine for WorkspaceJoinRequestMachine {
    type State = JoinRequestStatus;
    type Event = JoinRequestEvent;
    type Effect = JoinRequestEffect;
    type Error = JoinRequestRefusal;

    fn transition(status: &JoinRequestStatus, event: JoinRequestEvent) -> StateMachineResult<Self> {
        use GovernanceEventAction as Action;
        use JoinRequestResolution as Reason;
        use JoinRequestState as State;
        match (*status, event) {
            (
                JoinRequestStatus::Ended { .. },
                JoinRequestEvent::Withdraw
                | JoinRequestEvent::Expire
                | JoinRequestEvent::Decide { .. }
                | JoinRequestEvent::Supersede(_),
            ) => Err(TransitionError::Domain(JoinRequestRefusal::AlreadyTerminal)),
            (JoinRequestStatus::Pending, JoinRequestEvent::Withdraw) => ended(
                State::Withdrawn,
                Reason::RequesterWithdrew,
                Action::JoinWithdrawn,
                false,
            ),
            (JoinRequestStatus::Pending, JoinRequestEvent::Expire) => {
                ended(State::Expired, Reason::Expired, Action::JoinExpired, false)
            }
            (
                JoinRequestStatus::Pending,
                JoinRequestEvent::Decide {
                    requester_standing_unchanged: false,
                    ..
                },
            ) => ended(
                State::Declined,
                Reason::RequesterStandingChanged,
                Action::JoinDeclined,
                false,
            ),
            (
                JoinRequestStatus::Pending,
                JoinRequestEvent::Decide {
                    decision: JoinDecision::Approve,
                    requester_standing_unchanged: true,
                },
            ) => ended(
                State::Approved,
                Reason::ManagerApproved,
                Action::JoinApproved,
                true,
            ),
            (
                JoinRequestStatus::Pending,
                JoinRequestEvent::Decide {
                    decision: JoinDecision::Decline,
                    requester_standing_unchanged: true,
                },
            ) => ended(
                State::Declined,
                Reason::ManagerDeclined,
                Action::JoinDeclined,
                false,
            ),
            (JoinRequestStatus::Pending, JoinRequestEvent::Supersede(cause)) => ended(
                State::Superseded,
                match cause {
                    SupersedeCause::DirectEnrollment => Reason::DirectEnrollment,
                    SupersedeCause::WorkspaceArchived => Reason::WorkspaceArchived,
                },
                Action::JoinSuperseded,
                false,
            ),
        }
    }

    fn transitions() -> &'static [Transition] {
        const fn ends(event: &'static str, to: &'static str) -> Transition {
            Transition {
                from: "pending",
                event,
                to,
                terminal: true,
            }
        }
        const TABLE: &[Transition] = &[
            ends("withdraw", "withdrawn"),
            ends("expire", "expired"),
            ends("decide", "approved"),
            ends("decide", "declined"),
            ends("supersede", "superseded"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "workspace_join_request_machine_test.rs"]
mod tests;
