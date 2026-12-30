#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed wake answers (R1, R12) and first-fire answers (P7, R8). An answer reports what
//! Central arranged or observed; none of them says a session accepted a message unless a
//! delivery's own state says so. An answer is accepted only for the request it answers: the
//! same kind, every identity the request named, the very page it asked for, and every listed
//! item inside its filters.
use super::schema_mirrors::FinishReasonSchema;
use super::wake_reconciliation::DeliveryReconciliation;
use super::wake_views::{CancelDeliveryOutcome, WakeDeliveryView, WakeSummaryView};
use super::{
    FirstFireCursor, NextActionMismatch, OperationId, WakeListPage, WakeOperationError,
    WakeOperationKind, WakePageLimit, WakeRequestSubject,
};
use crate::automation_timing::{DeliveryId, FinishReason, OccurrenceId, TimingRule};
use crate::central_mail::MessageDelivery;
use crate::{PostText, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{ChangeId, WakeId};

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
    /// Central cannot tell whether it was applied; show the wake or delivery it named, or,
    /// for a send, which names no wake yet, list the wakes.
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
    /// write, since only writes are recorded. A recorded failure is a write's, so it never
    /// says to send the write again without its operation id.
    #[must_use]
    pub fn concerns(&self, queried: &OperationId) -> bool {
        match self {
            Self::Applied { answer } => answer.recorded_operation_id() == Some(queried),
            Self::InProgress { kind } | Self::Uncertain { kind } => kind.is_write(),
            Self::Failed { error } => {
                error.operation_id.as_ref() == Some(queried)
                    && NextActionMismatch::check_for_write(error.next_action).is_ok()
            }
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
    /// The wake is arranged: Central saved it to fire at `nextDueAt` and end at `expiresAt`.
    /// The receipt confirms the arrangement only, never delivery or acceptance. A repeat of
    /// the same send is answered with this recorded receipt, possibly after deliveries have
    /// already happened; each delivery reports its own state.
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
    /// One page of wakes, without their saved text, echoing the page it answers: at most
    /// `limit` wakes after `afterWakeId`, in ascending wake id order (UUIDv7 keyset order),
    /// each above `afterWakeId`. `nextAfterWakeId` is at or above the last wake listed, and
    /// above `afterWakeId` on an empty page, so following it never revisits a page.
    Listed {
        limit: WakePageLimit,
        after_wake_id: Option<WakeId>,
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
    /// The pause, resume or cancel found the wake with nothing left to run, and Central
    /// finished it instead of doing what was `requested`: its end had come (`timeLimit`), or
    /// a paused wake's last occurrence went by while it was paused (`completed`). The finish
    /// is recorded as `latestChangeId`; a repeat of the request returns this same answer.
    Finished {
        operation_id: OperationId,
        requested: WakeLifecycleCommand,
        wake_id: WakeId,
        #[schemars(with = "FinishReasonSchema")]
        reason: FinishReason,
        latest_change_id: ChangeId,
        /// What finishing did to the wake's latest delivery.
        delivery_outcome: CancelDeliveryOutcome,
    },
    /// One page of a wake's deliveries, echoing the page it answers: at most `limit`
    /// deliveries after `afterDeliveryId`, in ascending delivery id order (UUIDv7 keyset
    /// order), each above `afterDeliveryId`. `nextAfterDeliveryId` is at or above the last
    /// delivery listed, and above `afterDeliveryId` on an empty page.
    DeliveriesListed {
        wake_id: WakeId,
        limit: WakePageLimit,
        after_delivery_id: Option<DeliveryId>,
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
    /// Central has scheduled another attempt. Delivery is still unconfirmed.
    DeliveryRetryScheduled {
        operation_id: OperationId,
        delivery_id: DeliveryId,
    },
    RetiredDeliveryDiscarded {
        operation_id: OperationId,
        delivery_id: DeliveryId,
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
            | Self::Finished { operation_id, .. }
            | Self::DeliveryRetryScheduled { operation_id, .. }
            | Self::RetiredDeliveryDiscarded { operation_id, .. }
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
    /// every identity the answer carries matching the request's, a page that echoes the page
    /// asked for, holds no more than its limit and continues forward, every listed item inside
    /// the request's filters, and an operation lookup's status about the operation looked up.
    #[must_use]
    pub fn answers(&self, subject: &WakeRequestSubject) -> bool {
        let operation = |id: &OperationId| subject.operation_id.as_ref() == Some(id);
        let wake = |id: &WakeId| subject.wake_id.as_ref() == Some(id);
        let delivery = |id: &DeliveryId| subject.delivery_id.as_ref() == Some(id);
        let kind = |expected: WakeOperationKind| subject.kind == expected;
        let within = |limit: &WakePageLimit, count: usize| count <= usize::from(limit.get());
        match self {
            Self::Created { operation_id, .. } => {
                kind(WakeOperationKind::Send) && operation(operation_id)
            }
            Self::Listed {
                limit,
                after_wake_id,
                wakes,
                next_after_wake_id,
            } => {
                let Some(WakeListPage::Wakes {
                    limit: asked_limit,
                    after_wake_id: asked_after,
                }) = &subject.page
                else {
                    return false;
                };
                kind(WakeOperationKind::List)
                    && asked_after == after_wake_id
                    && asked_limit == limit
                    && within(limit, wakes.len())
                    && continues_forward(
                        after_wake_id.as_ref(),
                        wakes.iter().map(|listed| &listed.wake_id),
                        next_after_wake_id.as_ref(),
                    )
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
            Self::Finished {
                operation_id,
                requested,
                wake_id,
                ..
            } => kind(requested.kind()) && operation(operation_id) && wake(wake_id),
            Self::DeliveriesListed {
                wake_id,
                limit,
                after_delivery_id,
                deliveries,
                next_after_delivery_id,
            } => {
                let Some(WakeListPage::Deliveries {
                    limit: asked_limit,
                    after_delivery_id: asked_after,
                }) = &subject.page
                else {
                    return false;
                };
                kind(WakeOperationKind::DeliveryList)
                    && wake(wake_id)
                    && asked_after == after_delivery_id
                    && asked_limit == limit
                    && within(limit, deliveries.len())
                    && deliveries.iter().all(|listed| wake(&listed.wake_id))
                    && continues_forward(
                        after_delivery_id.as_ref(),
                        deliveries.iter().map(|listed| &listed.delivery_id),
                        next_after_delivery_id.as_ref(),
                    )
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
            Self::DeliveryRetryScheduled {
                operation_id,
                delivery_id,
            } => {
                kind(WakeOperationKind::RetryDelivery)
                    && operation(operation_id)
                    && delivery(delivery_id)
            }
            Self::RetiredDeliveryDiscarded {
                operation_id,
                delivery_id,
            } => {
                kind(WakeOperationKind::DiscardDelivery)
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

/// The lifecycle command a wake answered `finished` to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeLifecycleCommand {
    Pause,
    Resume,
    Cancel,
}

impl WakeLifecycleCommand {
    /// The operation kind of the request this command was.
    #[must_use]
    pub fn kind(self) -> WakeOperationKind {
        match self {
            Self::Pause => WakeOperationKind::Pause,
            Self::Resume => WakeOperationKind::Resume,
            Self::Cancel => WakeOperationKind::Cancel,
        }
    }
}

/// Whether a page keeps ascending keyset order (UUIDv7 ids sort by when they were made): every
/// item strictly above the one before it, the first above the cursor the page continued from;
/// and the continuation at or above the last item, or, on an empty page, strictly above that
/// cursor. Each page then starts strictly above the last, so following continuations can never
/// return to a page, repeat an item or loop through any number of pages.
fn continues_forward<'page, Cursor: Ord + 'page>(
    after: Option<&'page Cursor>,
    items: impl IntoIterator<Item = &'page Cursor>,
    next: Option<&'page Cursor>,
) -> bool {
    let mut last_listed = None;
    for item in items {
        if last_listed.or(after).is_some_and(|below| item <= below) {
            return false;
        }
        last_listed = Some(item);
    }
    match (next, last_listed, after) {
        (None, _, _) => true,
        (Some(next), Some(last), _) => next >= last,
        (Some(next), None, Some(after)) => next > after,
        (Some(_), None, None) => true,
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
