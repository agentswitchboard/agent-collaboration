#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! E6 Tool-Call Operation (`mcp_operations`, `switchboard-mcp-portal` program
//! design §4; D13, D14): at-most-once external dispatch. The 1:1 mirror of
//! `packages/state-machine-core/src/mcp-operation-machine.ts`.
//!
//! An armed operation that does not settle before its armed deadline (+60s;
//! Vault's fetch timeout is 45s) ends ambiguous and is never retried; a late
//! settle is refused `AlreadyAmbiguous`. A pending operation whose approval is
//! declined, withdrawn or expired closes not-dispatched without ever arming.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::mcp_control_plane::{
    McpAmbiguousReason, McpDispatchLeaseId, McpNotDispatchedReason, McpToolApprovalId,
};

/// How long an armed operation may wait for its settle.
pub const MCP_OPERATION_ARMED_DEADLINE_MS: i64 = 60_000;
/// The largest bounded result Central keeps for a Router reconnect.
pub const MCP_OPERATION_MAX_RESULT_BYTES: u32 = 256 * 1024;

/// Where one operation stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpOperationStatus {
    /// The effective mode was allow: armed directly.
    Ready,
    /// The effective mode was ask: waiting on its approval.
    Pending {
        approval: McpToolApprovalId,
    },
    Armed {
        lease: McpDispatchLeaseId,
        armed_deadline_ms: i64,
    },
    Completed {
        lease: McpDispatchLeaseId,
        result_size_bytes: u32,
    },
    Ambiguous {
        reason: McpAmbiguousReason,
    },
    NotDispatched {
        reason: McpNotDispatchedReason,
    },
    ResultExpired,
}

/// The reasons a settle itself may report; the deadline reason belongs to the
/// sweep alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettledAmbiguousReason {
    VaultFetchTimeout,
    PortalDropped,
    NetworkError,
}

impl SettledAmbiguousReason {
    #[must_use]
    pub const fn reason(self) -> McpAmbiguousReason {
        match self {
            Self::VaultFetchTimeout => McpAmbiguousReason::VaultFetchTimeout,
            Self::PortalDropped => McpAmbiguousReason::PortalDropped,
            Self::NetworkError => McpAmbiguousReason::NetworkError,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpOperationEvent {
    Arm {
        lease: McpDispatchLeaseId,
        now_ms: i64,
    },
    CloseNotDispatched {
        reason: McpNotDispatchedReason,
    },
    SettleCompleted {
        lease: McpDispatchLeaseId,
        now_ms: i64,
        result_size_bytes: u32,
    },
    SettleAmbiguous {
        lease: McpDispatchLeaseId,
        reason: SettledAmbiguousReason,
    },
    ArmedDeadlineReached {
        now_ms: i64,
    },
    RetentionElapsed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpOperationEffect {
    ScheduleArmedDeadline { armed_deadline_ms: i64 },
    StoreBoundedResult { lease: McpDispatchLeaseId },
    ReportAmbiguous { reason: McpAmbiguousReason },
    ReportNotDispatched { reason: McpNotDispatchedReason },
    PurgeResult,
}

/// Why the machine refused an event. Every refusal changes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpOperationRefusal {
    LeaseMismatch,
    ArmedDeadlinePassed,
    ResultTooLarge,
    /// A settle after the operation already ended ambiguous.
    AlreadyAmbiguous,
    DeadlineNotReached,
}

impl StateTag for McpOperationStatus {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Pending { .. } => "pending",
            Self::Armed { .. } => "armed",
            Self::Completed { .. } => "completed",
            Self::Ambiguous { .. } => "ambiguous",
            Self::NotDispatched { .. } => "not_dispatched",
            Self::ResultExpired => "result_expired",
        }
    }

    fn is_terminal(&self) -> bool {
        match self {
            Self::Ready | Self::Pending { .. } | Self::Armed { .. } | Self::Completed { .. } => {
                false
            }
            Self::Ambiguous { .. } | Self::NotDispatched { .. } | Self::ResultExpired => true,
        }
    }
}

impl EventTag for McpOperationEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Arm { .. } => "arm",
            Self::CloseNotDispatched { .. } => "close_not_dispatched",
            Self::SettleCompleted { .. } => "settle_completed",
            Self::SettleAmbiguous { .. } => "settle_ambiguous",
            Self::ArmedDeadlineReached { .. } => "armed_deadline_reached",
            Self::RetentionElapsed => "retention_elapsed",
        }
    }
}

impl RefusalTag for McpOperationRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::LeaseMismatch => "lease_mismatch",
            Self::ArmedDeadlinePassed => "armed_deadline_passed",
            Self::ResultTooLarge => "result_too_large",
            Self::AlreadyAmbiguous => "already_ambiguous",
            Self::DeadlineNotReached => "deadline_not_reached",
        }
    }
}

/// The operation machine.
pub struct McpOperationMachine;

type Result_ = StateMachineResult<McpOperationMachine>;

fn moved(next: McpOperationStatus, effects: Vec<McpOperationEffect>) -> Result_ {
    Ok((next, effects))
}

fn refused(refusal: McpOperationRefusal) -> Result_ {
    Err(TransitionError::Domain(refusal))
}

fn not_allowed(status: &McpOperationStatus, event: &McpOperationEvent) -> Result_ {
    Err(TransitionError::NotAllowed {
        state: status.state_tag(),
        event: event.event_tag(),
    })
}

fn arm(lease: McpDispatchLeaseId, now_ms: i64) -> Result_ {
    let armed_deadline_ms = now_ms.saturating_add(MCP_OPERATION_ARMED_DEADLINE_MS);
    moved(
        McpOperationStatus::Armed {
            lease,
            armed_deadline_ms,
        },
        vec![McpOperationEffect::ScheduleArmedDeadline { armed_deadline_ms }],
    )
}

fn end_ambiguous(reason: McpAmbiguousReason) -> Result_ {
    moved(
        McpOperationStatus::Ambiguous { reason },
        vec![McpOperationEffect::ReportAmbiguous { reason }],
    )
}

fn transition_armed(
    status: &McpOperationStatus,
    held: &McpDispatchLeaseId,
    armed_deadline_ms: i64,
    event: McpOperationEvent,
) -> Result_ {
    use McpOperationEvent as Event;
    use McpOperationRefusal as Refusal;
    match event {
        Event::SettleCompleted {
            lease,
            now_ms,
            result_size_bytes,
        } => {
            if &lease != held {
                return refused(Refusal::LeaseMismatch);
            }
            if now_ms >= armed_deadline_ms {
                return refused(Refusal::ArmedDeadlinePassed);
            }
            if result_size_bytes > MCP_OPERATION_MAX_RESULT_BYTES {
                return refused(Refusal::ResultTooLarge);
            }
            moved(
                McpOperationStatus::Completed {
                    lease: lease.clone(),
                    result_size_bytes,
                },
                vec![McpOperationEffect::StoreBoundedResult { lease }],
            )
        }
        Event::SettleAmbiguous { lease, reason } => {
            if &lease != held {
                return refused(Refusal::LeaseMismatch);
            }
            end_ambiguous(reason.reason())
        }
        Event::ArmedDeadlineReached { now_ms } => {
            if now_ms < armed_deadline_ms {
                return refused(Refusal::DeadlineNotReached);
            }
            end_ambiguous(McpAmbiguousReason::ArmedDeadlineElapsed)
        }
        event
        @ (Event::Arm { .. } | Event::CloseNotDispatched { .. } | Event::RetentionElapsed) => {
            not_allowed(status, &event)
        }
    }
}

impl StateMachine for McpOperationMachine {
    type State = McpOperationStatus;
    type Event = McpOperationEvent;
    type Effect = McpOperationEffect;
    type Error = McpOperationRefusal;

    fn transition(status: &McpOperationStatus, event: McpOperationEvent) -> Result_ {
        use McpOperationEvent as Event;
        use McpOperationStatus as Status;
        match (status, event) {
            (Status::Ready | Status::Pending { .. }, Event::Arm { lease, now_ms }) => {
                arm(lease, now_ms)
            }
            (Status::Pending { .. }, Event::CloseNotDispatched { reason }) => moved(
                Status::NotDispatched { reason },
                vec![McpOperationEffect::ReportNotDispatched { reason }],
            ),
            (
                Status::Ready,
                event @ (Event::CloseNotDispatched { .. }
                | Event::SettleCompleted { .. }
                | Event::SettleAmbiguous { .. }
                | Event::ArmedDeadlineReached { .. }
                | Event::RetentionElapsed),
            )
            | (
                Status::Pending { .. },
                event @ (Event::SettleCompleted { .. }
                | Event::SettleAmbiguous { .. }
                | Event::ArmedDeadlineReached { .. }
                | Event::RetentionElapsed),
            ) => not_allowed(status, &event),
            (
                Status::Armed {
                    lease,
                    armed_deadline_ms,
                },
                event,
            ) => transition_armed(status, lease, *armed_deadline_ms, event),
            (Status::Completed { .. }, Event::RetentionElapsed) => {
                moved(Status::ResultExpired, vec![McpOperationEffect::PurgeResult])
            }
            // A repeated settle after completion is a duplicate delivery of an older step.
            (
                Status::Completed { .. },
                Event::SettleCompleted { .. } | Event::SettleAmbiguous { .. },
            ) => Err(TransitionError::Stale),
            (
                Status::Completed { .. },
                event @ (Event::Arm { .. }
                | Event::CloseNotDispatched { .. }
                | Event::ArmedDeadlineReached { .. }),
            ) => not_allowed(status, &event),
            // Post-deadline settles never resurrect an ambiguous operation.
            (Status::Ambiguous { .. }, Event::SettleCompleted { .. }) => {
                refused(McpOperationRefusal::AlreadyAmbiguous)
            }
            (
                Status::Ambiguous { .. },
                Event::Arm { .. }
                | Event::CloseNotDispatched { .. }
                | Event::SettleAmbiguous { .. }
                | Event::ArmedDeadlineReached { .. }
                | Event::RetentionElapsed,
            )
            | (Status::NotDispatched { .. } | Status::ResultExpired, _) => {
                Err(TransitionError::Stale)
            }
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
            step("ready", "arm", "armed", false),
            step("pending", "arm", "armed", false),
            step("pending", "close_not_dispatched", "not_dispatched", true),
            step("armed", "settle_completed", "completed", false),
            step("armed", "settle_ambiguous", "ambiguous", true),
            step("armed", "armed_deadline_reached", "ambiguous", true),
            step("completed", "retention_elapsed", "result_expired", true),
        ];
        TABLE
    }
}

impl McpOperationMachine {
    /// Apply one event: the next status and its effects, or why nothing moved.
    pub fn apply(
        status: &McpOperationStatus,
        event: McpOperationEvent,
    ) -> Result<(McpOperationStatus, Vec<McpOperationEffect>), McpOperationOutcomeError> {
        <Self as StateMachine>::transition(status, event).map_err(|error| match error {
            TransitionError::Domain(refusal) => McpOperationOutcomeError::Refused(refusal),
            TransitionError::NotAllowed { .. } => McpOperationOutcomeError::NotAllowed,
            TransitionError::Stale => McpOperationOutcomeError::Stale,
        })
    }
}

/// Why an operation did not move, as callers act on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpOperationOutcomeError {
    Refused(McpOperationRefusal),
    NotAllowed,
    /// A duplicate of an older step: the operation already moved past it.
    Stale,
}

#[cfg(test)]
#[path = "mcp_operation_machine_test.rs"]
mod tests;
