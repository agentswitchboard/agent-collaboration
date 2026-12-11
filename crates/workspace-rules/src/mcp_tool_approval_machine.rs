#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! E7 Tool Approval on System 2 `durable_action_approvals` (`kind =
//! 'mcp_tool_call'`, `switchboard-mcp-portal` program design §4; D11). The 1:1
//! mirror of `packages/state-machine-core/src/mcp-approval-machine.ts`.
//!
//! Human decision only in v1: no `auto_decide`, no agent decision, no pass-on.
//! A personal-account approval (F-35) accepts a decision only from its pinned
//! owner. An approval is consumed at most once, together with arming its E6
//! operation; a second consume is refused `AlreadyConsumed`. An approved but
//! unconsumed approval expires at its consume deadline (decision time + 10
//! minutes) and that expiry closes its operation not-dispatched. Pure: times
//! travel in the events.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::PersonId;
use workspace_model::mcp_control_plane::McpDispatchLeaseId;

/// How long an approved approval may wait to be consumed.
pub const MCP_APPROVAL_CONSUME_WINDOW_MS: i64 = 10 * 60 * 1000;

/// Where one tool approval stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpToolApprovalStatus {
    Pending {
        expires_at_ms: i64,
        /// The personal account's owner (F-35); `None` for org and no-auth.
        required_approver: Option<PersonId>,
    },
    ApprovedUnconsumed {
        decided_by: PersonId,
        consume_deadline_ms: i64,
    },
    Consumed {
        decided_by: PersonId,
        armed_lease: McpDispatchLeaseId,
    },
    Declined {
        decided_by: PersonId,
    },
    Withdrawn,
    Expired,
    Superseded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpToolApprovalEvent {
    Approve {
        approver: PersonId,
        now_ms: i64,
    },
    Decline {
        approver: PersonId,
        now_ms: i64,
    },
    /// The caller cancelled, or its session ended before a decision.
    Withdraw,
    Supersede,
    Expire {
        now_ms: i64,
    },
    /// One ACID SQLite transaction consumes the approval and arms its operation.
    Consume {
        lease: McpDispatchLeaseId,
        now_ms: i64,
    },
}

/// What the caller runs after a move.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpToolApprovalEffect {
    ScheduleConsumeDeadline { consume_deadline_ms: i64 },
    ArmOperation { lease: McpDispatchLeaseId },
    CloseOperationNotDispatched,
}

/// Why the machine refused an event. Every refusal changes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpToolApprovalRefusal {
    /// A personal approval decided by anyone but its owner (F-35).
    ApproverNotPermitted,
    /// A decision at or after the approval's expiry.
    ApprovalWindowClosed,
    NotApproved,
    AlreadyConsumed,
    ConsumeDeadlinePassed,
    /// An expiry before its deadline.
    DeadlineNotReached,
}

impl StateTag for McpToolApprovalStatus {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Pending { .. } => "pending",
            Self::ApprovedUnconsumed { .. } => "approved_unconsumed",
            Self::Consumed { .. } => "consumed",
            Self::Declined { .. } => "declined",
            Self::Withdrawn => "withdrawn",
            Self::Expired => "expired",
            Self::Superseded => "superseded",
        }
    }

    fn is_terminal(&self) -> bool {
        match self {
            Self::Pending { .. } | Self::ApprovedUnconsumed { .. } => false,
            Self::Consumed { .. }
            | Self::Declined { .. }
            | Self::Withdrawn
            | Self::Expired
            | Self::Superseded => true,
        }
    }
}

impl EventTag for McpToolApprovalEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Approve { .. } => "approve",
            Self::Decline { .. } => "decline",
            Self::Withdraw => "withdraw",
            Self::Supersede => "supersede",
            Self::Expire { .. } => "expire",
            Self::Consume { .. } => "consume",
        }
    }
}

impl RefusalTag for McpToolApprovalRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::ApproverNotPermitted => "approver_not_permitted",
            Self::ApprovalWindowClosed => "approval_window_closed",
            Self::NotApproved => "not_approved",
            Self::AlreadyConsumed => "already_consumed",
            Self::ConsumeDeadlinePassed => "consume_deadline_passed",
            Self::DeadlineNotReached => "deadline_not_reached",
        }
    }
}

/// The tool approval machine.
pub struct McpToolApprovalMachine;

type Result_ = StateMachineResult<McpToolApprovalMachine>;

fn moved(next: McpToolApprovalStatus, effects: Vec<McpToolApprovalEffect>) -> Result_ {
    Ok((next, effects))
}

fn refused(refusal: McpToolApprovalRefusal) -> Result_ {
    Err(TransitionError::Domain(refusal))
}

fn not_allowed(status: &McpToolApprovalStatus, event: &McpToolApprovalEvent) -> Result_ {
    Err(TransitionError::NotAllowed {
        state: status.state_tag(),
        event: event.event_tag(),
    })
}

fn decide_pending(
    expires_at_ms: i64,
    required_approver: Option<&PersonId>,
    approver: PersonId,
    now_ms: i64,
    approve: bool,
) -> Result_ {
    if required_approver.is_some_and(|owner| owner != &approver) {
        return refused(McpToolApprovalRefusal::ApproverNotPermitted);
    }
    if now_ms >= expires_at_ms {
        return refused(McpToolApprovalRefusal::ApprovalWindowClosed);
    }
    if !approve {
        return moved(
            McpToolApprovalStatus::Declined {
                decided_by: approver,
            },
            vec![McpToolApprovalEffect::CloseOperationNotDispatched],
        );
    }
    let consume_deadline_ms = now_ms.saturating_add(MCP_APPROVAL_CONSUME_WINDOW_MS);
    moved(
        McpToolApprovalStatus::ApprovedUnconsumed {
            decided_by: approver,
            consume_deadline_ms,
        },
        vec![McpToolApprovalEffect::ScheduleConsumeDeadline {
            consume_deadline_ms,
        }],
    )
}

impl StateMachine for McpToolApprovalMachine {
    type State = McpToolApprovalStatus;
    type Event = McpToolApprovalEvent;
    type Effect = McpToolApprovalEffect;
    type Error = McpToolApprovalRefusal;

    fn transition(status: &McpToolApprovalStatus, event: McpToolApprovalEvent) -> Result_ {
        use McpToolApprovalEffect as Effect;
        use McpToolApprovalEvent as Event;
        use McpToolApprovalRefusal as Refusal;
        use McpToolApprovalStatus as Status;
        match (status, event) {
            (
                Status::Pending {
                    expires_at_ms,
                    required_approver,
                },
                Event::Approve { approver, now_ms },
            ) => decide_pending(
                *expires_at_ms,
                required_approver.as_ref(),
                approver,
                now_ms,
                true,
            ),
            (
                Status::Pending {
                    expires_at_ms,
                    required_approver,
                },
                Event::Decline { approver, now_ms },
            ) => decide_pending(
                *expires_at_ms,
                required_approver.as_ref(),
                approver,
                now_ms,
                false,
            ),
            (Status::Pending { .. }, Event::Withdraw) => {
                moved(Status::Withdrawn, vec![Effect::CloseOperationNotDispatched])
            }
            (Status::Pending { .. }, Event::Supersede) => moved(
                Status::Superseded,
                vec![Effect::CloseOperationNotDispatched],
            ),
            (Status::Pending { expires_at_ms, .. }, Event::Expire { now_ms }) => {
                if now_ms < *expires_at_ms {
                    return refused(Refusal::DeadlineNotReached);
                }
                moved(Status::Expired, vec![Effect::CloseOperationNotDispatched])
            }
            (Status::Pending { .. }, Event::Consume { .. }) => refused(Refusal::NotApproved),
            (
                Status::ApprovedUnconsumed {
                    decided_by,
                    consume_deadline_ms,
                },
                Event::Consume { lease, now_ms },
            ) => {
                if now_ms >= *consume_deadline_ms {
                    return refused(Refusal::ConsumeDeadlinePassed);
                }
                moved(
                    Status::Consumed {
                        decided_by: decided_by.clone(),
                        armed_lease: lease.clone(),
                    },
                    vec![Effect::ArmOperation { lease }],
                )
            }
            (
                Status::ApprovedUnconsumed {
                    consume_deadline_ms,
                    ..
                },
                Event::Expire { now_ms },
            ) => {
                if now_ms < *consume_deadline_ms {
                    return refused(Refusal::DeadlineNotReached);
                }
                moved(Status::Expired, vec![Effect::CloseOperationNotDispatched])
            }
            (
                Status::ApprovedUnconsumed { .. },
                event @ (Event::Approve { .. }
                | Event::Decline { .. }
                | Event::Withdraw
                | Event::Supersede),
            ) => not_allowed(status, &event),
            (Status::Consumed { .. }, Event::Consume { .. }) => refused(Refusal::AlreadyConsumed),
            (
                Status::Consumed { .. },
                Event::Approve { .. }
                | Event::Decline { .. }
                | Event::Withdraw
                | Event::Supersede
                | Event::Expire { .. },
            )
            | (
                Status::Declined { .. } | Status::Withdrawn | Status::Expired | Status::Superseded,
                _,
            ) => Err(TransitionError::Stale),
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
            step("pending", "approve", "approved_unconsumed", false),
            step("pending", "decline", "declined", true),
            step("pending", "withdraw", "withdrawn", true),
            step("pending", "supersede", "superseded", true),
            step("pending", "expire", "expired", true),
            step("approved_unconsumed", "consume", "consumed", true),
            step("approved_unconsumed", "expire", "expired", true),
        ];
        TABLE
    }
}

impl McpToolApprovalMachine {
    /// Apply one event: the next status and its effects, or why nothing moved.
    pub fn apply(
        status: &McpToolApprovalStatus,
        event: McpToolApprovalEvent,
    ) -> Result<(McpToolApprovalStatus, Vec<McpToolApprovalEffect>), McpToolApprovalOutcomeError>
    {
        <Self as StateMachine>::transition(status, event).map_err(|error| match error {
            TransitionError::Domain(refusal) => McpToolApprovalOutcomeError::Refused(refusal),
            TransitionError::NotAllowed { .. } | TransitionError::Stale => {
                McpToolApprovalOutcomeError::AlreadyTerminal
            }
        })
    }
}

/// Why an approval did not move, as callers act on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpToolApprovalOutcomeError {
    Refused(McpToolApprovalRefusal),
    /// The approval is no longer pending (or approved, for a consume).
    AlreadyTerminal,
}

#[cfg(test)]
#[path = "mcp_tool_approval_machine_test.rs"]
mod tests;
