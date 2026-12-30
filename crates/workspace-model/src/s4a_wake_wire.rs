#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4a wake wire (P6, P7, P8): every wake operation a session, the owner or a Router sends
//! to Central, the first-fire wait, and the closed answers and actionable errors Central returns.
//!
//! The wire carries each request whole. Central's wake admission alone applies the timing rules
//! (UTC five-minute grid, seven-day limit) and refuses what breaks them; nothing is rounded.
//! A creation answer means the wake is arranged, never that a session accepted anything.
use crate::PostText;
use crate::automation_timing::{DeliveryId, ExpiryRule, TimingRule, WakeState};
use crate::central_mail::MessageDelivery;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, ChangeId, PersonId, SessionRef, WakeId};

mod schema_mirrors;
mod wake_answers;
mod wake_error_class;
mod wake_errors;
mod wake_reconciliation;
mod wake_views;
mod wake_wire_values;

pub use agent_automation::OperationId;
pub use schema_mirrors::{ExpiryRuleSchema, FinishReasonSchema, WakeStateSchema};
pub use wake_answers::{
    FirstFireAnswer, FirstFireReply, FirstFireResult, WakeAnswer, WakeCommandReply,
    WakeLifecycleCommand, WakeOperationStatus, WakeResult,
};
pub use wake_error_class::{
    NextActionMismatch, WakeChangeExtent, WakeErrorClass, WakeFieldName, WakeNextAction,
    WakeObservedState,
};
pub use wake_errors::{WakeErrorCode, WakeErrorStage, WakeOperationError};
pub use wake_reconciliation::{DeliveryEvidence, DeliveryReconciliation, ReconciliationMismatch};
pub use wake_views::{
    CancelDeliveryOutcome, FirstFireView, WakeDeliveryFailureReason, WakeDeliveryState,
    WakeDeliveryView, WakeSummaryView,
};
pub use wake_wire_values::{
    DEFAULT_FIRST_FIRE_WAIT_SECONDS, DEFAULT_WAKE_PAGE_LIMIT, FirstFireCursor,
    FirstFireWaitSeconds, MAX_FIRST_FIRE_CURSOR_BYTES, MAX_FIRST_FIRE_WAIT_SECONDS,
    MAX_WAKE_LIST_PAGE_BYTES, MAX_WAKE_PAGE_LIMIT, WakePageLimit, WakeWireValueError,
};

/// Every wake due time sits on a UTC mark this many seconds apart; off-grid is refused.
pub const WAKE_GRID_SECONDS: u32 = 300;
/// The longest a wake may run (seven days). Longer-lived work uses schedules.
pub const WAKE_MAX_LIFETIME_SECONDS: u32 = 604_800;

/// Who sends a wake request, or who made a wake: an agent session or the organization owner.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeActor {
    Session { session: SessionRef },
    Owner { person_id: PersonId },
}

/// What a send does when its target session already holds a wake (one wake per session).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OnExistingWake {
    /// Refuse with `wakeExists`, naming the existing wake.
    Refuse,
    /// Cancel the existing wake and arrange this one, when the caller may manage it.
    Replace,
}

/// A wake list filter on where each wake is in its life.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeStateFilter {
    Active,
    Paused,
    Cancelled,
    Finished,
}

impl WakeStateFilter {
    /// Whether a wake in `state` belongs to this filter.
    #[must_use]
    pub fn admits(self, state: WakeState) -> bool {
        match (self, state) {
            (Self::Active, WakeState::Active)
            | (Self::Paused, WakeState::Paused)
            | (Self::Cancelled, WakeState::Cancelled)
            | (Self::Finished, WakeState::Finished { .. }) => true,
            (
                Self::Active,
                WakeState::Paused | WakeState::Cancelled | WakeState::Finished { .. },
            )
            | (
                Self::Paused,
                WakeState::Active | WakeState::Cancelled | WakeState::Finished { .. },
            )
            | (
                Self::Cancelled,
                WakeState::Active | WakeState::Paused | WakeState::Finished { .. },
            )
            | (Self::Finished, WakeState::Active | WakeState::Paused | WakeState::Cancelled) => {
                false
            }
        }
    }
}

/// The filters a wake list asked for, echoed in its reply's subject so every listed wake can
/// be checked against them: none may lie outside the state or the target the caller named.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeListFilter {
    pub state: Option<WakeStateFilter>,
    pub target: Option<SessionRef>,
}

impl WakeListFilter {
    /// Whether `wake` lies inside every filter the list named.
    #[must_use]
    pub fn admits(&self, wake: &WakeSummaryView) -> bool {
        self.state.is_none_or(|state| state.admits(wake.state))
            && self
                .target
                .as_ref()
                .is_none_or(|target| target == &wake.target)
    }
}

/// The page a list asked for: at most `limit` items, after the cursor it continues from.
/// Echoed in the reply's subject and in the page itself, so a first page is never taken for a
/// continuation, one continuation for another, or a page longer than the caller asked for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "of",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeListPage {
    Wakes {
        limit: WakePageLimit,
        after_wake_id: Option<WakeId>,
    },
    Deliveries {
        limit: WakePageLimit,
        after_delivery_id: Option<DeliveryId>,
    },
}

/// One wake request as it crosses to Central: the proven caller and the operation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeCommand {
    pub caller: WakeActor,
    pub operation: WakeOperation,
}

/// The S4a wake operations (P6, P8). Every write names the caller's UUIDv7
/// `operationId`, so a repeat is recognised and answered once.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeOperation {
    /// Arrange a wake that delivers `text` to `target` as an ordinary message.
    Send {
        operation_id: OperationId,
        target: SessionRef,
        /// Due times sit on the UTC 5-minute grid (300 seconds): `at` is a 5-minute mark,
        /// `seconds` a positive multiple of 300, cron selects only 5-minute marks. Off-grid
        /// timing is refused, never rounded. A one-shot is due within 7 days.
        #[schemars(extend("x-gridSeconds" = 300, "x-maxDueHorizonSeconds" = 604_800))]
        timing: TimingRule,
        /// Required. A one-shot may say `none` and ends 24 hours (86400 seconds) after it is
        /// due, or names an end at most that long after it is due. A repeating wake names its
        /// end, at most 7 days (604800 seconds) after creation; longer-lived work uses
        /// schedules.
        #[schemars(with = "schema_mirrors::ExpiryRuleSchema")]
        #[schemars(extend(
            "x-maxOneShotExpiryAfterDueSeconds" = 86_400,
            "x-maxRepeatingLifetimeSeconds" = 604_800
        ))]
        expiry: ExpiryRule,
        text: PostText,
        delivery_mode: MessageDelivery,
        /// The session incarnation the message must reach; absent reaches whichever holds it.
        #[serde(default)]
        generation_guard: Option<CentralSessionId>,
        on_existing: OnExistingWake,
    },
    List {
        #[serde(default)]
        state: Option<WakeStateFilter>,
        #[serde(default)]
        target: Option<SessionRef>,
        #[serde(default)]
        limit: WakePageLimit,
        /// Continue after this wake, from the previous page's `nextAfterWakeId`.
        #[serde(default)]
        after_wake_id: Option<WakeId>,
    },
    Show {
        wake_id: WakeId,
    },
    Cancel {
        operation_id: OperationId,
        wake_id: WakeId,
        /// Refuse unless the wake's latest change is still this one.
        #[serde(default)]
        expected_change_id: Option<ChangeId>,
    },
    Pause {
        operation_id: OperationId,
        wake_id: WakeId,
        #[serde(default)]
        expected_change_id: Option<ChangeId>,
    },
    Resume {
        operation_id: OperationId,
        wake_id: WakeId,
        #[serde(default)]
        expected_change_id: Option<ChangeId>,
    },
    DeliveryList {
        wake_id: WakeId,
        #[serde(default)]
        limit: WakePageLimit,
        #[serde(default)]
        after_delivery_id: Option<DeliveryId>,
    },
    DeliveryShow {
        delivery_id: DeliveryId,
    },
    /// Settle an uncertain delivery from evidence Central reads; no caller marks it delivered.
    DeliveryReconcile {
        operation_id: OperationId,
        delivery_id: DeliveryId,
    },
    /// Discard an uncertain or retired delivery.
    DeliveryDiscard {
        operation_id: OperationId,
        delivery_id: DeliveryId,
    },
    /// Schedule one further attempt for the wake's latest retired delivery.
    RetryDelivery {
        operation_id: OperationId,
        delivery_id: DeliveryId,
    },
    /// Only discard if the delivery is still retired.
    DiscardDelivery {
        operation_id: OperationId,
        delivery_id: DeliveryId,
    },
    OperationShow {
        operation_id: OperationId,
    },
}

/// The kind of a wake operation, named in its reply's subject.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeOperationKind {
    Send,
    List,
    Show,
    Cancel,
    Pause,
    Resume,
    DeliveryList,
    DeliveryShow,
    DeliveryReconcile,
    DeliveryDiscard,
    RetryDelivery,
    DiscardDelivery,
    OperationShow,
}

impl WakeOperationKind {
    /// Whether operations of this kind change Central's state (and so are recorded by
    /// `operationId`).
    #[must_use]
    pub fn is_write(self) -> bool {
        match self {
            Self::Send
            | Self::Cancel
            | Self::Pause
            | Self::Resume
            | Self::DeliveryReconcile
            | Self::RetryDelivery
            | Self::DiscardDelivery
            | Self::DeliveryDiscard => true,
            Self::List
            | Self::Show
            | Self::DeliveryList
            | Self::DeliveryShow
            | Self::OperationShow => false,
        }
    }
}

/// What one wake request is about. Central echoes it whole in the reply, so the link refuses
/// an answer that belongs to another request, or a list page outside the filters or the page
/// asked for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeRequestSubject {
    pub kind: WakeOperationKind,
    pub operation_id: Option<OperationId>,
    pub wake_id: Option<WakeId>,
    pub delivery_id: Option<DeliveryId>,
    /// A list's filters; present exactly on a list.
    pub list_filter: Option<WakeListFilter>,
    /// The page a list or a delivery list asked for; present exactly on those two.
    pub page: Option<WakeListPage>,
}

impl WakeOperation {
    #[must_use]
    pub fn kind(&self) -> WakeOperationKind {
        match self {
            Self::Send { .. } => WakeOperationKind::Send,
            Self::List { .. } => WakeOperationKind::List,
            Self::Show { .. } => WakeOperationKind::Show,
            Self::Cancel { .. } => WakeOperationKind::Cancel,
            Self::Pause { .. } => WakeOperationKind::Pause,
            Self::Resume { .. } => WakeOperationKind::Resume,
            Self::DeliveryList { .. } => WakeOperationKind::DeliveryList,
            Self::DeliveryShow { .. } => WakeOperationKind::DeliveryShow,
            Self::DeliveryReconcile { .. } => WakeOperationKind::DeliveryReconcile,
            Self::DeliveryDiscard { .. } => WakeOperationKind::DeliveryDiscard,
            Self::RetryDelivery { .. } => WakeOperationKind::RetryDelivery,
            Self::DiscardDelivery { .. } => WakeOperationKind::DiscardDelivery,
            Self::OperationShow { .. } => WakeOperationKind::OperationShow,
        }
    }

    /// The caller's operation identity: on every write, and on the operation lookup.
    #[must_use]
    pub fn operation_id(&self) -> Option<&OperationId> {
        match self {
            Self::Send { operation_id, .. }
            | Self::Cancel { operation_id, .. }
            | Self::Pause { operation_id, .. }
            | Self::Resume { operation_id, .. }
            | Self::DeliveryReconcile { operation_id, .. }
            | Self::DeliveryDiscard { operation_id, .. }
            | Self::RetryDelivery { operation_id, .. }
            | Self::DiscardDelivery { operation_id, .. }
            | Self::OperationShow { operation_id } => Some(operation_id),
            Self::List { .. }
            | Self::Show { .. }
            | Self::DeliveryList { .. }
            | Self::DeliveryShow { .. } => None,
        }
    }

    /// The wake the request names, when it names one.
    #[must_use]
    pub fn wake_id(&self) -> Option<&WakeId> {
        match self {
            Self::Show { wake_id }
            | Self::Cancel { wake_id, .. }
            | Self::Pause { wake_id, .. }
            | Self::Resume { wake_id, .. }
            | Self::DeliveryList { wake_id, .. } => Some(wake_id),
            Self::Send { .. }
            | Self::List { .. }
            | Self::DeliveryShow { .. }
            | Self::DeliveryReconcile { .. }
            | Self::DeliveryDiscard { .. }
            | Self::RetryDelivery { .. }
            | Self::DiscardDelivery { .. }
            | Self::OperationShow { .. } => None,
        }
    }

    /// The delivery the request names, when it names one.
    #[must_use]
    pub fn delivery_id(&self) -> Option<&DeliveryId> {
        match self {
            Self::DeliveryShow { delivery_id }
            | Self::DeliveryReconcile { delivery_id, .. }
            | Self::RetryDelivery { delivery_id, .. }
            | Self::DiscardDelivery { delivery_id, .. }
            | Self::DeliveryDiscard { delivery_id, .. } => Some(delivery_id),
            Self::Send { .. }
            | Self::List { .. }
            | Self::Show { .. }
            | Self::Cancel { .. }
            | Self::Pause { .. }
            | Self::Resume { .. }
            | Self::DeliveryList { .. }
            | Self::OperationShow { .. } => None,
        }
    }

    /// Whether the operation changes Central's state (and so is recorded by `operationId`).
    #[must_use]
    pub fn is_write(&self) -> bool {
        self.kind().is_write()
    }

    /// A list's filters; `None` for every other operation.
    #[must_use]
    pub fn list_filter(&self) -> Option<WakeListFilter> {
        match self {
            Self::List { state, target, .. } => Some(WakeListFilter {
                state: *state,
                target: target.clone(),
            }),
            Self::Send { .. }
            | Self::Show { .. }
            | Self::Cancel { .. }
            | Self::Pause { .. }
            | Self::Resume { .. }
            | Self::DeliveryList { .. }
            | Self::DeliveryShow { .. }
            | Self::DeliveryReconcile { .. }
            | Self::DeliveryDiscard { .. }
            | Self::RetryDelivery { .. }
            | Self::DiscardDelivery { .. }
            | Self::OperationShow { .. } => None,
        }
    }

    /// The page a list or a delivery list asked for; `None` for every other operation.
    #[must_use]
    pub fn page(&self) -> Option<WakeListPage> {
        match self {
            Self::List {
                limit,
                after_wake_id,
                ..
            } => Some(WakeListPage::Wakes {
                limit: *limit,
                after_wake_id: after_wake_id.clone(),
            }),
            Self::DeliveryList {
                limit,
                after_delivery_id,
                ..
            } => Some(WakeListPage::Deliveries {
                limit: *limit,
                after_delivery_id: after_delivery_id.clone(),
            }),
            Self::Send { .. }
            | Self::Show { .. }
            | Self::Cancel { .. }
            | Self::Pause { .. }
            | Self::Resume { .. }
            | Self::DeliveryShow { .. }
            | Self::DeliveryReconcile { .. }
            | Self::DeliveryDiscard { .. }
            | Self::RetryDelivery { .. }
            | Self::DiscardDelivery { .. }
            | Self::OperationShow { .. } => None,
        }
    }

    #[must_use]
    pub fn subject(&self) -> WakeRequestSubject {
        WakeRequestSubject {
            kind: self.kind(),
            operation_id: self.operation_id().cloned(),
            wake_id: self.wake_id().cloned(),
            delivery_id: self.delivery_id().cloned(),
            list_filter: self.list_filter(),
            page: self.page(),
        }
    }
}

/// Wait until a wake first fires (P7). Firing is not delivery: the answer never says the
/// session accepted the message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitFirstFireRequest {
    pub caller: WakeActor,
    /// The caller's UUIDv7 for this one wait, echoed in its reply so no other wait's answer
    /// or cursor can be taken for it. A wait is a read: it is never recorded.
    pub wait_id: OperationId,
    pub wake_id: WakeId,
    #[serde(default)]
    pub timeout_seconds: FirstFireWaitSeconds,
    /// The cursor a previous `timedOut` answer returned, to continue that wait.
    #[serde(default)]
    pub after_cursor: Option<FirstFireCursor>,
}

#[cfg(test)]
#[path = "s4a_wake_wire_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4a_wake_wire_consistency_test.rs"]
mod consistency_tests;

#[cfg(test)]
#[path = "s4a_wake_wire_correlation_test.rs"]
mod correlation_tests;

#[cfg(test)]
#[path = "s4a_wake_wire_resend_test.rs"]
mod resend_tests;
