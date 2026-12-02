#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed wake answers (R1, R12) and first-fire answers (P7, R8). An answer reports what
//! Central arranged or observed; none of them says a session accepted a message unless a
//! delivery's own state says so.
use super::schema_mirrors::{FinishReasonSchema, WakeStateSchema};
use super::{
    FirstFireCursor, OperationId, WakeActor, WakeOperationError, WakeOperationKind,
    WakeRequestSubject,
};
use crate::automation_timing::{DeliveryId, FinishReason, OccurrenceId, TimingRule, WakeState};
use crate::central_mail::MessageDelivery;
use crate::{PostText, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, SessionRef, WakeId};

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
    /// It ended without reaching the session: failed, retired or discarded.
    NotDelivered,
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
}

/// The wake's first fire: the occurrence that fired and when. Not delivery acceptance.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstFireView {
    pub occurrence_id: OccurrenceId,
    pub due_at: Timestamp,
    pub fired_at: Timestamp,
}

/// One wake as Central holds it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeView {
    pub wake_id: WakeId,
    pub creator: WakeActor,
    pub target: SessionRef,
    pub text: PostText,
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
}

/// What evidence a reconcile found for an uncertain delivery (R15). Central settles the
/// delivery only from this evidence; no caller can mark a delivery delivered.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DeliveryEvidence {
    /// The session's Router reports it accepted the message.
    AcceptedBySession { accepted_at: Timestamp },
    /// The session's Router reports the message never reached it.
    NotDelivered {},
    /// No evidence either way; the delivery stays uncertain.
    NoEvidence {},
}

impl DeliveryEvidence {
    /// Whether a reconcile on this evidence can leave the delivery in `state` (R10, R15):
    /// acceptance leaves it accepted; no evidence leaves it uncertain; evidence that it never
    /// reached the session either ends it (failed, retired or discarded) or, for a first
    /// attempt known not submitted for a reason that may pass, queues its one retry
    /// (undispatched). Every other pair contradicts the evidence.
    #[must_use]
    pub fn allows_state(&self, state: WakeDeliveryState) -> bool {
        match (self, state) {
            (Self::AcceptedBySession { .. }, WakeDeliveryState::Accepted)
            | (
                Self::NotDelivered {},
                WakeDeliveryState::NotDelivered | WakeDeliveryState::Undispatched,
            )
            | (Self::NoEvidence {}, WakeDeliveryState::Uncertain) => true,
            (
                Self::AcceptedBySession { .. },
                WakeDeliveryState::Undispatched
                | WakeDeliveryState::Dispatching
                | WakeDeliveryState::Uncertain
                | WakeDeliveryState::NotDelivered,
            )
            | (
                Self::NotDelivered {},
                WakeDeliveryState::Dispatching
                | WakeDeliveryState::Uncertain
                | WakeDeliveryState::Accepted,
            )
            | (
                Self::NoEvidence {},
                WakeDeliveryState::Undispatched
                | WakeDeliveryState::Dispatching
                | WakeDeliveryState::Accepted
                | WakeDeliveryState::NotDelivered,
            ) => false,
        }
    }
}

/// A reconcile answer's evidence names a state it cannot leave the delivery in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the reconcile evidence cannot leave the delivery in this state")]
pub struct ReconciliationMismatch;

/// What a reconcile found and the state it left the delivery in, as Central reports it. The
/// two always agree ([`DeliveryEvidence::allows_state`]): one cannot be built or decoded
/// otherwise. `notDelivered` evidence with an `undispatched` state means the delivery has not
/// reached the session and is queued for its one retry; it is not over.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeliveryReconciliation {
    operation_id: OperationId,
    delivery_id: DeliveryId,
    evidence: DeliveryEvidence,
    state: WakeDeliveryState,
}

impl DeliveryReconciliation {
    pub fn new(
        operation_id: OperationId,
        delivery_id: DeliveryId,
        evidence: DeliveryEvidence,
        state: WakeDeliveryState,
    ) -> Result<Self, ReconciliationMismatch> {
        if !evidence.allows_state(state) {
            return Err(ReconciliationMismatch);
        }
        Ok(Self {
            operation_id,
            delivery_id,
            evidence,
            state,
        })
    }

    #[must_use]
    pub fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    #[must_use]
    pub fn delivery_id(&self) -> &DeliveryId {
        &self.delivery_id
    }

    #[must_use]
    pub fn evidence(&self) -> &DeliveryEvidence {
        &self.evidence
    }

    #[must_use]
    pub fn state(&self) -> WakeDeliveryState {
        self.state
    }
}

/// The reconciliation's fields before the evidence and state are checked against each other.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeliveryReconciliationFields {
    operation_id: OperationId,
    delivery_id: DeliveryId,
    evidence: DeliveryEvidence,
    state: WakeDeliveryState,
}

impl<'de> Deserialize<'de> for DeliveryReconciliation {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let fields = DeliveryReconciliationFields::deserialize(input)?;
        Self::new(
            fields.operation_id,
            fields.delivery_id,
            fields.evidence,
            fields.state,
        )
        .map_err(serde::de::Error::custom)
    }
}

/// What Central recorded for one operation id.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeOperationStatus {
    Applied { kind: WakeOperationKind },
    Failed { error: Box<WakeOperationError> },
    NotFound {},
}

/// Every answer a wake operation can return.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeAnswer {
    /// The wake is arranged: Central saved it and will fire it at `nextDueAt`. Nothing has
    /// reached the session; each delivery reports its own state.
    Created {
        wake_id: WakeId,
        operation_id: OperationId,
        delivery_mode: MessageDelivery,
        timing: TimingRule,
        next_due_at: Timestamp,
        expires_at: Timestamp,
        /// The wake this one replaced and cancelled, when the send asked to replace.
        replaced_wake_id: Option<WakeId>,
    },
    Listed {
        wakes: Vec<WakeView>,
        next_after_wake_id: Option<WakeId>,
    },
    Shown {
        wake: Box<WakeView>,
    },
    Cancelled {
        operation_id: OperationId,
        wake_id: WakeId,
    },
    Paused {
        operation_id: OperationId,
        wake_id: WakeId,
    },
    Resumed {
        operation_id: OperationId,
        wake_id: WakeId,
        next_due_at: Option<Timestamp>,
    },
    DeliveriesListed {
        wake_id: WakeId,
        deliveries: Vec<WakeDeliveryView>,
        next_after_delivery_id: Option<DeliveryId>,
    },
    DeliveryShown {
        delivery: WakeDeliveryView,
    },
    /// The evidence a reconcile found and the state Central left the delivery in.
    DeliveryReconciled(DeliveryReconciliation),
    DeliveryDiscarded {
        operation_id: OperationId,
        delivery_id: DeliveryId,
    },
    OperationShown {
        operation_id: OperationId,
        status: WakeOperationStatus,
    },
}

impl WakeAnswer {
    /// Whether this answer can answer the request the subject names: the same operation kind,
    /// and every identity the answer carries matching the request's.
    #[must_use]
    pub fn answers(&self, subject: &WakeRequestSubject) -> bool {
        let operation = |id: &OperationId| subject.operation_id.as_ref() == Some(id);
        let wake = |id: &WakeId| subject.wake_id.as_ref() == Some(id);
        let delivery = |id: &DeliveryId| subject.delivery_id.as_ref() == Some(id);
        let kind = |expected: WakeOperationKind| subject.kind == expected;
        match self {
            Self::Created { operation_id, .. } => {
                kind(WakeOperationKind::Send) && operation(operation_id)
            }
            Self::Listed { .. } => kind(WakeOperationKind::List),
            Self::Shown { wake: shown } => kind(WakeOperationKind::Show) && wake(&shown.wake_id),
            Self::Cancelled {
                operation_id,
                wake_id,
            } => kind(WakeOperationKind::Cancel) && operation(operation_id) && wake(wake_id),
            Self::Paused {
                operation_id,
                wake_id,
            } => kind(WakeOperationKind::Pause) && operation(operation_id) && wake(wake_id),
            Self::Resumed {
                operation_id,
                wake_id,
                ..
            } => kind(WakeOperationKind::Resume) && operation(operation_id) && wake(wake_id),
            Self::DeliveriesListed {
                wake_id,
                deliveries,
                ..
            } => {
                kind(WakeOperationKind::DeliveryList)
                    && wake(wake_id)
                    && deliveries.iter().all(|listed| wake(&listed.wake_id))
            }
            Self::DeliveryShown { delivery: shown } => {
                kind(WakeOperationKind::DeliveryShow) && delivery(&shown.delivery_id)
            }
            Self::DeliveryReconciled(reconciled) => {
                kind(WakeOperationKind::DeliveryReconcile)
                    && operation(reconciled.operation_id())
                    && delivery(reconciled.delivery_id())
            }
            Self::DeliveryDiscarded {
                operation_id,
                delivery_id,
            } => {
                kind(WakeOperationKind::DeliveryDiscard)
                    && operation(operation_id)
                    && delivery(delivery_id)
            }
            Self::OperationShown { operation_id, .. } => {
                kind(WakeOperationKind::OperationShow) && operation(operation_id)
            }
        }
    }
}

/// A wake operation's outcome: its closed answer or its actionable error.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum WakeResult {
    Answered(WakeAnswer),
    Failed(WakeOperationError),
}

/// Central's reply to one wake command, echoing the request's subject.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeCommandReply {
    pub subject: WakeRequestSubject,
    pub result: WakeResult,
}

/// How one first-fire wait ended (P7, R8). `fired` is the wake firing, not delivery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FirstFireAnswer {
    /// The wake fired its first occurrence. Whether the session accepted the message is the
    /// delivery's state, not this answer.
    Fired {
        occurrence_id: OccurrenceId,
        due_at: Timestamp,
        fired_at: Timestamp,
    },
    Paused {},
    Cancelled {},
    FinishedWithoutFiring {
        #[schemars(with = "FinishReasonSchema")]
        reason: FinishReason,
    },
    /// The wait ran out; send the cursor back to continue it.
    TimedOut {
        cursor: FirstFireCursor,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum FirstFireResult {
    Answered(FirstFireAnswer),
    Failed(WakeOperationError),
}

/// Central's reply to one first-fire wait, echoing the wake it waited on.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstFireReply {
    pub wake_id: WakeId,
    pub result: FirstFireResult,
}
