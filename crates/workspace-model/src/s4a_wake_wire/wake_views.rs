#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! What the wake answers show: one wake without its saved text (lists and the shown wake's
//! summary), one delivery, the first fire, and what a cancel did to the latest delivery. A
//! delivery that may have reached the session is always said so, even once it is discarded.
use super::WakeActor;
use super::schema_mirrors::WakeStateSchema;
use crate::Timestamp;
use crate::automation_timing::{DeliveryId, OccurrenceId, TimingRule, WakeState};
use crate::central_mail::MessageDelivery;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, ChangeId, SessionRef, WakeId};

/// What Central last learned about one delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeDeliveryState {
    /// Pending or waiting for its one retry: nothing has left Central.
    Undispatched,
    /// A hand-off is in flight.
    Dispatching,
    /// A hand-off's result was lost; it may have been delivered.
    Uncertain,
    /// The session accepted it.
    Accepted,
    /// It ended without reaching the session: failed, retired, or discarded before any
    /// hand-off could have reached it.
    NotDelivered,
    /// It was discarded after a hand-off whose result was lost: the session may already have
    /// it. Never re-send it by hand without checking the session.
    DiscardedPossiblyDelivered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeDeliveryFailureReason {
    SessionGone,
    SessionClosed,
    MachineRevoked,
    GenerationMismatch,
    MachineNotConnected,
    RetryableRefusal,
    Discarded,
}

/// One delivery of a wake's message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeDeliveryView {
    pub delivery_id: DeliveryId,
    pub wake_id: WakeId,
    pub occurrence_id: OccurrenceId,
    /// The latest due tick this delivery stands for; later ticks collapse into it.
    pub covered_through_at: Timestamp,
    pub state: WakeDeliveryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<WakeDeliveryFailureReason>,
}

/// The wake's first fire: the occurrence that fired and when. Not delivery acceptance.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstFireView {
    pub occurrence_id: OccurrenceId,
    pub due_at: Timestamp,
    pub fired_at: Timestamp,
}

/// One wake as Central holds it, without its saved text. Lists carry only this; the text is
/// returned beside it only by `show`, to a caller Central allowed to see the wake.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeSummaryView {
    pub wake_id: WakeId,
    pub creator: WakeActor,
    pub target: SessionRef,
    pub delivery_mode: MessageDelivery,
    pub generation_guard: Option<CentralSessionId>,
    pub timing: TimingRule,
    pub created_at: Timestamp,
    /// Exclusive: nothing fires at or after it.
    pub expires_at: Timestamp,
    #[schemars(with = "WakeStateSchema")]
    pub state: WakeState,
    /// Frozen while paused; absent once the wake has ended.
    pub next_due_at: Option<Timestamp>,
    pub first_fire: Option<FirstFireView>,
    pub latest_delivery: Option<WakeDeliveryView>,
    /// The change that last moved the wake. Send it as `expectedChangeId` to cancel, pause or
    /// resume only the wake as it was shown.
    pub latest_change_id: ChangeId,
}

/// What a cancel did to the wake's latest delivery, as the wake machine reports it. Accepted
/// input is never recalled; a hand-off in flight or uncertain may still reach the session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CancelDeliveryOutcome {
    /// The wake never fired a delivery.
    NoDelivery,
    /// The wake had already finished; its last delivery has not left Central and still will.
    StillPending,
    /// The delivery had not left Central and now never will.
    Dropped,
    /// A hand-off was in flight: the session may still accept it; a known failure discards it.
    HandoffInFlight,
    /// A hand-off's result was lost: the session may already have it; nothing retries it.
    PossiblyDelivered,
    /// The session had already accepted it; it stays with the session.
    AlreadyAccepted,
    /// The latest delivery had already ended without reaching the session.
    NotDelivered,
    /// The latest delivery was discarded after a hand-off whose result was lost: the session
    /// may already have it.
    DiscardedPossiblyDelivered,
}
