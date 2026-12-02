#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed wake answers (R1, R12) and first-fire answers (P7, R8). An answer reports what
//! Central arranged or observed; none of them says a session accepted a message unless a
//! delivery's own state says so. An answer is accepted only for the request it answers: the
//! same kind, every identity the request named, and every listed item inside its filters.
use super::schema_mirrors::FinishReasonSchema;
use super::wake_reconciliation::DeliveryReconciliation;
use super::wake_views::{CancelDeliveryOutcome, WakeDeliveryView, WakeSummaryView};
use super::{
    FirstFireCursor, OperationId, WakeOperationError, WakeOperationKind, WakeRequestSubject,
};
use crate::automation_timing::{DeliveryId, FinishReason, OccurrenceId, TimingRule};
use crate::central_mail::MessageDelivery;
use crate::{PostText, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::WakeId;

/// What Central recorded for one operation id. A lost or uncertain write is recovered from
/// here: an applied operation returns the very answer Central recorded for it, so a lost
/// creation reply yields its wake id and receipt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WakeOperationStatus {
    /// Applied: the answer Central recorded, as a repeat of the operation would return it.
    Applied {
        answer: Box<WakeAnswer>,
    },
    /// Admitted and still being applied; show it again before deciding anything.
    InProgress {
        kind: WakeOperationKind,
    },
    /// Central cannot tell whether it was applied; show the wake or delivery it named.
    Uncertain {
        kind: WakeOperationKind,
    },
    Failed {
        error: Box<WakeOperationError>,
    },
    /// Central holds no record of this id: never received, or its record has expired.
    NotFound {},
}

impl WakeOperationStatus {
    /// Whether this status is about the operation that was looked up: a recorded answer or
    /// failure names that same operation id, and an operation in progress or uncertain is a
    /// write, since only writes are recorded.
    #[must_use]
    pub fn concerns(&self, queried: &OperationId) -> bool {
        match self {
            Self::Applied { answer } => answer.recorded_operation_id() == Some(queried),
            Self::InProgress { kind } | Self::Uncertain { kind } => kind.is_write(),
            Self::Failed { error } => error.operation_id.as_ref() == Some(queried),
            Self::NotFound {} => true,
        }
    }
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
    /// One page of wakes, without their saved text.
    Listed {
        wakes: Vec<WakeSummaryView>,
        next_after_wake_id: Option<WakeId>,
    },
    /// One wake and its saved text.
    Shown {
        wake: Box<WakeSummaryView>,
        text: PostText,
    },
    Cancelled {
        operation_id: OperationId,
        wake_id: WakeId,
        /// What the cancel did to the wake's latest delivery.
        delivery_outcome: CancelDeliveryOutcome,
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
        /// The discarded delivery's hand-off result was lost: the session may already have it.
        possibly_delivered: bool,
    },
    OperationShown {
        operation_id: OperationId,
        status: WakeOperationStatus,
    },
}

impl WakeAnswer {
    /// The operation id a write's answer is recorded under; reads and lookups have none.
    #[must_use]
    pub fn recorded_operation_id(&self) -> Option<&OperationId> {
        match self {
            Self::Created { operation_id, .. }
            | Self::Cancelled { operation_id, .. }
            | Self::Paused { operation_id, .. }
            | Self::Resumed { operation_id, .. }
            | Self::DeliveryDiscarded { operation_id, .. } => Some(operation_id),
            Self::DeliveryReconciled(reconciled) => Some(reconciled.operation_id()),
            Self::Listed { .. }
            | Self::Shown { .. }
            | Self::DeliveriesListed { .. }
            | Self::DeliveryShown { .. }
            | Self::OperationShown { .. } => None,
        }
    }

    /// Whether this answer can answer the request the subject names: the same operation kind,
    /// every identity the answer carries matching the request's, every listed item inside the
    /// request's filters, and an operation lookup's status about the operation looked up.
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
            Self::Listed { wakes, .. } => {
                kind(WakeOperationKind::List)
                    && subject
                        .list_filter
                        .as_ref()
                        .is_some_and(|filter| wakes.iter().all(|listed| filter.admits(listed)))
            }
            Self::Shown { wake: shown, .. } => {
                kind(WakeOperationKind::Show) && wake(&shown.wake_id)
            }
            Self::Cancelled {
                operation_id,
                wake_id,
                ..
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
                ..
            } => {
                kind(WakeOperationKind::DeliveryDiscard)
                    && operation(operation_id)
                    && delivery(delivery_id)
            }
            Self::OperationShown {
                operation_id,
                status,
            } => {
                kind(WakeOperationKind::OperationShow)
                    && operation(operation_id)
                    && status.concerns(operation_id)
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

/// Central's reply to one first-fire wait, echoing the wait it answers: its caller-made wait
/// id, the wake it waited on, and the cursor it continued from.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstFireReply {
    pub wait_id: OperationId,
    pub wake_id: WakeId,
    pub after_cursor: Option<FirstFireCursor>,
    pub result: FirstFireResult,
}
