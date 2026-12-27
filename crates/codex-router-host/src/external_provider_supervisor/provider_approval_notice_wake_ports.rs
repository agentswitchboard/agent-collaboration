//! Port traits and boundary outcome types for sleeping-parent approval wakes (`T-0257`).

use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalNoticeDeliveryPort, ApprovalRequestId, CentralSessionId,
};

/// Result of checking a session's local provider record and saved desired state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WakeSavedStateCheck {
    Open,
    ClosedOrArchived,
    MissingRecord,
    Unreadable,
}

/// Outcome of one shared `ensure_provider_session_loaded(..., LoadPolicy::MayLoad)` attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WakeSessionLoad {
    Loaded,
    LiveElsewhere,
    GoneForGood(&'static str),
    FailedForNow,
}

/// Result of offering one queued notice across the composite's awake tiers during
/// `WakeSessionLoad::LiveElsewhere`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwakeTierOfferOutcome {
    Settled,
    FallbackNudge,
    NotSettled,
}

/// Composition-root port supplying saved-state inspection, shared session loading, awake-tier
/// redelivery on `LiveElsewhere`, and fallback nudges on give-up.
pub(crate) trait ApprovalNoticeWakePort: Send + Sync {
    fn check_saved_state(&self, target: &SessionRef) -> BoxFuture<'static, WakeSavedStateCheck>;

    fn load_session(&self, target: &SessionRef) -> BoxFuture<'static, WakeSessionLoad>;

    fn offer_awake_tiers(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, AwakeTierOfferOutcome>;

    fn enqueue_fallback(
        &self,
        session: CentralSessionId,
        request_ids: Vec<ApprovalRequestId>,
    ) -> BoxFuture<'static, ()>;
}

/// Managed notice adapter called by `CompositeApprovalNoticeDeliveryPort` in two steps.
pub(crate) trait ManagedApprovalNoticePort: ApprovalNoticeDeliveryPort {
    fn wake_if_managed(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery>;
}
