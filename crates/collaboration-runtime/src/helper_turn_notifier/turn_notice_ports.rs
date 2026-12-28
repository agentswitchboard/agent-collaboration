#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Ports and fact types for notifying a delegate helper's parent when a helper turn ends (T-0286).

use session_event_model::{InputId, LocalCause, StopReason, TurnLostReason, TurnOutcome};
use std::{future::Future, pin::Pin};
use workspace_model::{PostText, RequestId, SessionRef};

/// How a helper's turn ended, including a Router stop that cut off an open turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HelperTurnOutcome {
    Ended {
        stop_reason: StopReason,
        local_cause: Option<LocalCause>,
    },
    Lost {
        reason: TurnLostReason,
    },
    /// A scheduled Codex turn ended because it needed an approval that nobody could give.
    ApprovalUnavailable,
    RouterStopped,
}

impl From<TurnOutcome> for HelperTurnOutcome {
    fn from(outcome: TurnOutcome) -> Self {
        match outcome {
            TurnOutcome::Ended {
                stop_reason,
                local_cause,
            } => Self::Ended {
                stop_reason,
                local_cause,
            },
            TurnOutcome::Lost { reason } => Self::Lost { reason },
        }
    }
}

/// Ordered turn lifecycle facts observed after session-log save or from Codex prompt lifecycle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HelperTurnFact {
    TurnStarted {
        session_id: String,
        turn_id: String,
        input_id: Option<InputId>,
        started_at_ms: i64,
    },
    InputAccepted {
        session_id: String,
        turn_id: String,
        input_id: InputId,
    },
    TurnEnded {
        session_id: String,
        turn_id: String,
        outcome: HelperTurnOutcome,
        at_ms: i64,
    },
    PreviousTurnEnded {
        session_id: String,
        turn_id: String,
        outcome: HelperTurnOutcome,
        at_ms: i64,
    },
    RestartInterrupted {
        session_id: String,
        turn_id: String,
        started_at_ms: i64,
    },
    /// Replayed history is never a new turn end and sends nothing.
    Replayed,
}

/// The parent resolved for a session that ended a turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HelperParentLookup {
    Session(SessionRef),
    NoneOrPerson,
    Unreadable(String),
}

/// Resolved helper address, `events_observe` target, and delegate parent for one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HelperParentResolution {
    Resolved {
        helper: SessionRef,
        observe_target: collaboration_protocol::SessionRef,
        parent: HelperParentLookup,
    },
    /// The helper's parent has a `parent_central_session_id` that is not known on this Mac
    /// (for example a Lead on another Mac or a retired local credential).
    ParentNotKnownOnThisMac,
    NotApplicable,
    Unreadable(String),
}

/// One direct message the notifier writes to the outbox in the helper's name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HelperTurnNoticeWrite {
    pub helper: SessionRef,
    pub parent: SessionRef,
    pub request_id: RequestId,
    pub body: PostText,
}

pub type NotifierFuture<'call, T> = Pin<Box<dyn Future<Output = T> + Send + 'call>>;

/// Host-supplied ports for resolving delegate parents, reading optional titles, and submitting
/// silent outbox messages without active-caller admission.
pub trait HelperTurnNoticePorts: Send + Sync {
    /// Resolves the helper's address and delegate parent. When `stopping` is true, must never
    /// wait on front settlement or Central; if the front is not settled, returns `Unreadable`.
    fn resolve_parent<'call>(
        &'call self,
        session_id: &'call str,
        stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution>;

    fn helper_title<'call>(
        &'call self,
        session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>>;

    /// Writes `write` directly to the local outbox on disk with `notify_sender = 0`.
    /// When `stopping` is true, must never wait on front settlement or Central.
    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>>;
}
