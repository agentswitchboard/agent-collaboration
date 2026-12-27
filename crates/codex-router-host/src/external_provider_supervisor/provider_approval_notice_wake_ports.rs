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

/// Pre-load check of a Claude terminal registry before a wake starts a managed session.
/// A managed Claude session is loaded only when the terminal confirmed `Absent`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalPreLoadCheck {
    /// Confirmed not in any Claude terminal (or session belongs to another program).
    Absent,
    /// Terminal registry could not be read (`LiveUnreadable`, folder error, or > 5 s):
    /// do not load; retry on the wake's pauses.
    Unavailable,
    /// A Claude terminal claims this session: offer the awake tiers instead of loading.
    LiveElsewhere,
}

/// Result of offering one queued notice across the composite's awake tiers during
/// `WakeSessionLoad::LiveElsewhere`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AwakeTierOfferOutcome {
    Settled,
    FallbackNudge,
    NotSettled,
}

/// How a new wake begins when `wake_if_managed` keeps its first notice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WakeStartMode {
    /// Start the first load attempt immediately.
    LoadNow,
    /// Start already parked on the first backoff pause (used after a transient Claude
    /// terminal lookup failure so the wake retries on its own pauses).
    WaitAfterTransientLookup,
}

/// Composition-root port supplying saved-state inspection, terminal pre-load check, shared
/// session loading, awake-tier redelivery on `LiveElsewhere`, and fallback nudges on give-up.
pub(crate) trait ApprovalNoticeWakePort: Send + Sync {
    fn check_saved_state(&self, target: &SessionRef) -> BoxFuture<'static, WakeSavedStateCheck>;

    fn check_terminal_before_load(
        &self,
        _session: CentralSessionId,
    ) -> BoxFuture<'static, TerminalPreLoadCheck> {
        Box::pin(std::future::ready(TerminalPreLoadCheck::Absent))
    }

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
        start_mode: WakeStartMode,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery>;
}
