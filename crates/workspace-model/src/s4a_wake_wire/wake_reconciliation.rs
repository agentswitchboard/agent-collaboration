#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! A reconcile's evidence and the state it left the delivery in (R10, R15), which always
//! agree: one cannot be built or decoded otherwise.
use super::wake_views::WakeDeliveryState;
use super::{OperationId, WakeDeliveryFailureReason};
use crate::Timestamp;
use crate::automation_timing::DeliveryId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
    /// (undispatched). Every other pair contradicts the evidence; in particular a reconcile
    /// never leaves a delivery discarded-but-possibly-delivered, since its evidence settles
    /// whether the session has it.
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
                | WakeDeliveryState::NotDelivered
                | WakeDeliveryState::DiscardedPossiblyDelivered,
            )
            | (
                Self::NotDelivered {},
                WakeDeliveryState::Dispatching
                | WakeDeliveryState::Uncertain
                | WakeDeliveryState::Accepted
                | WakeDeliveryState::DiscardedPossiblyDelivered,
            )
            | (
                Self::NoEvidence {},
                WakeDeliveryState::Undispatched
                | WakeDeliveryState::Dispatching
                | WakeDeliveryState::Accepted
                | WakeDeliveryState::NotDelivered
                | WakeDeliveryState::DiscardedPossiblyDelivered,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_reason: Option<WakeDeliveryFailureReason>,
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
            failure_reason: None,
        })
    }

    #[must_use]
    pub fn failure_reason(&self) -> Option<WakeDeliveryFailureReason> {
        self.failure_reason
    }
    pub fn set_failure_reason(
        &mut self,
        reason: Option<WakeDeliveryFailureReason>,
    ) -> Result<(), ReconciliationMismatch> {
        if reason.is_some() && self.state != WakeDeliveryState::NotDelivered {
            return Err(ReconciliationMismatch);
        }
        self.failure_reason = reason;
        Ok(())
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_reason: Option<WakeDeliveryFailureReason>,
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
        .and_then(|mut answer| {
            answer.set_failure_reason(fields.failure_reason)?;
            Ok(answer)
        })
        .map_err(serde::de::Error::custom)
    }
}
