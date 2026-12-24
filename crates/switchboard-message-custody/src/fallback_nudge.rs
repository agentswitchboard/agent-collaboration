//! Local hints only. No operation here claims or acknowledges a delivery.
use workspace_ids::{ApprovalRequestId, MessageId, SessionRef};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WaitingFallbackPayload {
    Direct {
        message_ids: Vec<MessageId>,
    },
    Wake {
        message_ids: Vec<MessageId>,
    },
    ApprovalNotice {
        approval_ids: Vec<ApprovalRequestId>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitingFallbackBatch {
    pub target: SessionRef,
    pub payload: WaitingFallbackPayload,
}

/// Implementations must return immediately, even when the worker is saturated.
pub trait FallbackNudgePort: Send + Sync {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch);
    fn notify_inbox_read(&self, target: &SessionRef, message_ids: &[MessageId]);
    fn notify_approvals_observed(&self, target: &SessionRef, approval_ids: &[ApprovalRequestId]);
}
