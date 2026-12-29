//! Wire receipts for decisions the recipient inbox has committed.

use crate::{
    custody_operator::{CustodyOperatorEvent, inbox_scan},
    handover::{HandoffEvent, changes_for, receipt_answer},
};
use central_link_client::{
    ConnectionAttempt, CorrelatedReceiptResults, LinkLaneDisposition, SubmitReceiptsCommand,
};
use central_link_protocol::{
    CorrelationId, FreshCorrelationId, MAX_RECEIPTS, ProtocolError, Receipt, ReceiptBatch,
    ReceiptKind, ReceiptResult,
};
use router_clock::ClockInstant;
use std::collections::{BTreeMap, BTreeSet};
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffRow, HandoffCommit, HandoffReceiptState, InboxDecision,
    InboxReceipt, InboxReceiptRow, InboxRefusalReason, InboxStore, InboxStoreError,
    NoticeRefusalReason, WakeHandoff, WakeHandoffRow,
};
use workspace_ids::MessageId;
use workspace_model::{Timestamp, central_mail::MessageRefusal};

/// A frame the receipt pump prepares for one ready connection from committed decisions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceiptFrame {
    connection: ConnectionAttempt,
    correlation_id: CorrelationId,
    receipts: ReceiptBatch,
}

impl ReceiptFrame {
    #[must_use]
    pub fn command(&self, send_before: ClockInstant) -> SubmitReceiptsCommand {
        SubmitReceiptsCommand {
            connection: self.connection.clone(),
            send_before,
            correlation_id: self.correlation_id.clone(),
            receipts: self.receipts.clone(),
        }
    }
}

/// What custody learned from trying to confirm one receipt frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReceiptFrameOutcome {
    Confirmed { results: Vec<ReceiptResult> },
    RetryPending,
    StaleCompletion,
}

/// A local store or encoding failure reported by the receipt pump.
#[derive(Debug, thiserror::Error)]
pub enum ReceiptDeliveryError {
    #[error("unable to read or confirm stored inbox receipts")]
    Store(#[from] InboxStoreError),
    #[error("invalid receipt batch")]
    InvalidBatch(#[from] ProtocolError),
    #[error("invalid arrival time on the stored receipt for {0}")]
    InvalidArrivalTime(MessageId),
    #[error("invalid local receipt settlement time")]
    InvalidSettlementTime,
    #[error("the handover machine refused a receipt answer")]
    Handover(#[from] crate::handover::HandoverError),
}

#[derive(Default)]
enum ReceiptFlight {
    #[default]
    Idle,
    AwaitingAnswer(ReceiptFrame),
    WaitingForRetry(ReceiptFrame),
}

/// The custody task owns one pump. It retries a pending frame on the same connection and reads durable decisions on reconnect.
#[derive(Default)]
pub struct ReceiptDelivery {
    flight: ReceiptFlight,
}

impl ReceiptDelivery {
    /// Prepare at most one frame. The caller rechecks readiness when handing it to the driver.
    pub async fn prepare_frame(
        &mut self,
        store: &mut InboxStore,
        operator_events: &mut Vec<CustodyOperatorEvent>,
        connection: &ConnectionAttempt,
        now_ms: i64,
    ) -> Result<Option<ReceiptFrame>, ReceiptDeliveryError> {
        if matches!(&self.flight, ReceiptFlight::AwaitingAnswer(frame) if &frame.connection == connection)
        {
            return Ok(None);
        }
        let scanned = store.pending_receipts().await?;
        let corrupt_keys: BTreeSet<String> = scanned
            .corrupt_rows
            .iter()
            .map(|corrupt| corrupt.key.clone())
            .collect();
        let pending = inbox_scan(scanned, operator_events);
        let pending_generations: BTreeMap<MessageId, Option<u64>> = pending
            .iter()
            .map(|receipt| (receipt.message_id.clone(), receipt.target_generation))
            .collect();
        let retry = match &self.flight {
            ReceiptFlight::WaitingForRetry(frame)
                if &frame.connection == connection
                    && !frame.receipts.receipts().iter().any(|receipt| {
                        corrupt_keys.contains(receipt.message_id.as_str())
                            || pending_generations
                                .get(&receipt.message_id)
                                .is_some_and(|current| {
                                    *current
                                        != receipt
                                            .target_generation
                                            .map(|generation| generation.get())
                                })
                    }) =>
            {
                let frame = frame.clone();
                Some(frame)
            }
            ReceiptFlight::Idle
            | ReceiptFlight::AwaitingAnswer(_)
            | ReceiptFlight::WaitingForRetry(_) => None,
        };
        if let Some(frame) = retry {
            self.flight = ReceiptFlight::AwaitingAnswer(frame.clone());
            return Ok(Some(frame));
        }
        let owed = inbox_scan(store.owed_handoff_receipts().await?, operator_events);
        let mut direct = Vec::new();
        let mut wakes = Vec::new();
        for row in owed {
            match row {
                InboxReceiptRow::Direct(row) => direct.push(row),
                InboxReceiptRow::Wake(row) => wakes.push(row),
                InboxReceiptRow::Decision { .. } => {}
            }
        }
        let receipts = frame_receipts(pending, direct, wakes)?;
        if receipts.is_empty() {
            self.flight = ReceiptFlight::Idle;
            return Ok(None);
        }
        let frame = ReceiptFrame {
            connection: connection.clone(),
            correlation_id: FreshCorrelationId::mint_at(now_ms).wire_id().clone(),
            receipts: ReceiptBatch::new(receipts)?,
        };
        self.flight = ReceiptFlight::AwaitingAnswer(frame.clone());
        Ok(Some(frame))
    }

    /// Retire durable receipts only after an exact answer on the still-current connection.
    pub async fn settle_frame(
        &mut self,
        store: &mut InboxStore,
        operator_events: &mut Vec<CustodyOperatorEvent>,
        submitted: ReceiptFrame,
        current_connection: Option<&ConnectionAttempt>,
        disposition: LinkLaneDisposition<CorrelatedReceiptResults>,
        now_ms: i64,
    ) -> Result<ReceiptFrameOutcome, ReceiptDeliveryError> {
        let ReceiptFlight::AwaitingAnswer(active) = &self.flight else {
            return Ok(ReceiptFrameOutcome::StaleCompletion);
        };
        if active != &submitted {
            return Ok(ReceiptFrameOutcome::StaleCompletion);
        }
        // Keep the same decisions. The socket may have spent this correlation
        // as soon as the frame started, even if confirmation fails locally.
        let mut retry = submitted.clone();
        if !matches!(&disposition, LinkLaneDisposition::NotReached { .. }) {
            retry.correlation_id = FreshCorrelationId::mint_at(now_ms).wire_id().clone();
        }
        self.flight = ReceiptFlight::WaitingForRetry(retry);
        if current_connection != Some(&submitted.connection) {
            return Ok(ReceiptFrameOutcome::StaleCompletion);
        }
        let LinkLaneDisposition::Answered {
            reply:
                CorrelatedReceiptResults {
                    correlation_id,
                    results,
                },
            ..
        } = disposition
        else {
            return Ok(ReceiptFrameOutcome::RetryPending);
        };
        if correlation_id != submitted.correlation_id
            || results.len() != submitted.receipts.receipts().len()
        {
            return Ok(ReceiptFrameOutcome::RetryPending);
        }

        let ids: Vec<_> = submitted
            .receipts
            .receipts()
            .iter()
            .map(|receipt| &receipt.message_id)
            .collect();
        let answered = inbox_scan(store.receipt_answer_rows(&ids).await?, operator_events);
        let rows: BTreeMap<_, _> = answered.iter().map(|row| (row.message_id(), row)).collect();
        let mut handoff_answers = vec![];
        for (receipt, result) in submitted
            .receipts
            .receipts()
            .iter()
            .zip(results.iter().copied())
        {
            let receipt_gen = receipt.target_generation.map(|generation| generation.get());
            let pending = rows
                .get(&receipt.message_id)
                .and_then(|row| row.pending_delivery_generation());
            // A retry after a partially committed local confirmation can
            // receive the same checked answer. Confirm only pending rows whose
            // stored generation still matches the receipt that was answered.
            match receipt.kind {
                ReceiptKind::Delivered { .. } => {
                    if pending == Some(receipt_gen) {
                        store
                            .mark_receipt_confirmed_for_generation(
                                &receipt.message_id,
                                receipt_gen,
                                now_ms,
                            )
                            .await?;
                    }
                }
                ReceiptKind::Seen { .. }
                | ReceiptKind::NotKnown {}
                | ReceiptKind::Refused {
                    reason: MessageRefusal::CannotSteer,
                } => {
                    handoff_answers.push((receipt.clone(), result));
                }
                ReceiptKind::Refused {
                    reason:
                        MessageRefusal::UnknownSession
                        | MessageRefusal::AmbiguousSession
                        | MessageRefusal::SessionClosed,
                } => {
                    if pending == Some(receipt_gen) {
                        store
                            .mark_receipt_confirmed_for_generation(
                                &receipt.message_id,
                                receipt_gen,
                                now_ms,
                            )
                            .await?;
                        continue;
                    }
                    if pending.is_some() {
                        // A strictly newer generation superseded this refusal while in flight.
                        continue;
                    }
                    handoff_answers.push((receipt.clone(), result));
                }
            }
        }
        if !handoff_answers.is_empty() {
            let now = Timestamp::from_timestamp_millis(now_ms)
                .ok_or(ReceiptDeliveryError::InvalidSettlementTime)?;
            for (receipt, result) in handoff_answers {
                let receipt_gen = receipt.target_generation.map(|generation| generation.get());
                let current = rows.get(&receipt.message_id).copied();
                if let Some(InboxReceiptRow::Wake(row)) = current
                    && row.target_generation == receipt_gen
                    && let Some((kind, settled)) = wake_receipt(row.handoff)
                    && kind == receipt.kind
                {
                    if store
                        .compare_and_set_wake_handoff(
                            &row.message_id,
                            &row.target,
                            row.handoff,
                            settled(receipt_answer(result)),
                            now,
                        )
                        .await?
                        != HandoffCommit::Committed
                    {
                        return Ok(ReceiptFrameOutcome::RetryPending);
                    }
                    continue;
                }
                // Skip a row whose owed receipt or generation is no longer the one sent.
                let Some(InboxReceiptRow::Direct(row)) = current else {
                    continue;
                };
                if row.target_generation != receipt_gen
                    || owed_handoff_receipt(row.handoff).as_ref() != Some(&receipt.kind)
                {
                    continue;
                };
                let (changes, _) = changes_for(
                    std::slice::from_ref(row),
                    HandoffEvent::ReceiptAnswered { result },
                )?;
                if store
                    .compare_and_set_direct_handoffs(&row.target, &changes, now)
                    .await?
                    != HandoffCommit::Committed
                {
                    return Ok(ReceiptFrameOutcome::RetryPending);
                }
            }
        }
        self.flight = ReceiptFlight::Idle;
        Ok(ReceiptFrameOutcome::Confirmed { results })
    }
}

/// Reserve one slot for each eligible final-receipt bucket. Use the rest in
/// custody, direct and wake order, with arrival order inside each bucket.
fn frame_receipts(
    pending: Vec<InboxReceipt>,
    direct: Vec<DirectHandoffRow>,
    wakes: Vec<WakeHandoffRow>,
) -> Result<Vec<Receipt>, ReceiptDeliveryError> {
    let mut wake_receipts = wakes
        .into_iter()
        .filter_map(|row| {
            // Wakes require an acknowledged Delivered receipt from an earlier frame.
            if !row.delivery_receipt_confirmed {
                return None;
            }
            let (kind, _) = wake_receipt(row.handoff)?;
            Some(Receipt {
                message_id: row.message_id,
                kind,
                target_generation: row.target_generation.and_then(|value| {
                    central_link_protocol::AttachmentGeneration::try_from(value).ok()
                }),
            })
        })
        .peekable();
    let wake_slots = usize::from(wake_receipts.peek().is_some());
    let custody_and_direct = MAX_RECEIPTS - wake_slots;

    // A direct final receipt may follow its Delivered receipt in this frame.
    let initial_with_direct_reservation: BTreeSet<_> = pending
        .iter()
        .take(custody_and_direct - 1)
        .map(|receipt| &receipt.message_id)
        .collect();
    let direct_slots = usize::from(direct.iter().any(|row| {
        (row.delivery_receipt_confirmed
            || initial_with_direct_reservation.contains(&row.message_id))
            && owed_handoff_receipt(row.handoff).is_some()
    }));
    let mut receipts = pending
        .into_iter()
        .take(custody_and_direct - direct_slots)
        .map(receipt_for_decision)
        .collect::<Result<Vec<_>, _>>()?;
    let initial_in_frame: BTreeSet<_> = receipts
        .iter()
        .map(|receipt| receipt.message_id.clone())
        .collect();
    receipts.extend(
        direct
            .into_iter()
            .filter_map(|row| {
                if !row.delivery_receipt_confirmed && !initial_in_frame.contains(&row.message_id) {
                    return None;
                }
                let kind = owed_handoff_receipt(row.handoff)?;
                Some(Receipt {
                    message_id: row.message_id,
                    kind,
                    target_generation: row.target_generation.and_then(|value| {
                        central_link_protocol::AttachmentGeneration::try_from(value).ok()
                    }),
                })
            })
            .take(custody_and_direct - receipts.len()),
    );
    receipts.extend(wake_receipts.take(MAX_RECEIPTS - receipts.len()));
    Ok(receipts)
}

/// The pending final receipt and how to record Central's answer on the same wake claim.
fn wake_receipt(
    handoff: WakeHandoff,
) -> Option<(ReceiptKind, impl FnOnce(HandoffReceiptState) -> WakeHandoff)> {
    let kind = match handoff {
        WakeHandoff::Seen {
            completed_at,
            receipt: HandoffReceiptState::Owed,
        } => ReceiptKind::Seen { completed_at },
        WakeHandoff::Refused {
            reason,
            receipt: HandoffReceiptState::Owed,
        } => ReceiptKind::Refused { reason },
        WakeHandoff::NotKnown {
            receipt: HandoffReceiptState::Owed,
        } => ReceiptKind::NotKnown {},
        WakeHandoff::Seen { .. }
        | WakeHandoff::Refused { .. }
        | WakeHandoff::NotKnown { .. }
        | WakeHandoff::Waiting
        | WakeHandoff::Writing { .. } => return None,
    };
    let pending_kind = kind.clone();
    let settled = move |receipt| match pending_kind {
        ReceiptKind::Seen { completed_at } => WakeHandoff::Seen {
            completed_at,
            receipt,
        },
        ReceiptKind::Refused { reason } => WakeHandoff::Refused { reason, receipt },
        ReceiptKind::NotKnown {} => WakeHandoff::NotKnown { receipt },
        ReceiptKind::Delivered { .. } => handoff,
    };
    Some((kind, settled))
}

/// The final receipt a handover row still owes central, if any.
fn owed_handoff_receipt(handoff: DirectHandoff) -> Option<ReceiptKind> {
    match handoff {
        DirectHandoff::Seen {
            completed_at,
            receipt: HandoffReceiptState::Owed,
        } => Some(ReceiptKind::Seen { completed_at }),
        DirectHandoff::NoticeRefused {
            reason,
            receipt: HandoffReceiptState::Owed,
        } => Some(ReceiptKind::Refused {
            reason: match reason {
                NoticeRefusalReason::CannotSteer => MessageRefusal::CannotSteer,
            },
        }),
        DirectHandoff::Waiting
        | DirectHandoff::Writing { .. }
        | DirectHandoff::PendingPickup { .. }
        | DirectHandoff::NotKnown
        | DirectHandoff::NotSeen { .. }
        | DirectHandoff::Seen { .. }
        | DirectHandoff::NoticeRefused { .. } => None,
    }
}

fn receipt_for_decision(stored: InboxReceipt) -> Result<Receipt, ReceiptDeliveryError> {
    let kind = match stored.decision {
        InboxDecision::Accepted => {
            let arrived_at =
                Timestamp::from_timestamp_millis(stored.received_at_ms).ok_or_else(|| {
                    ReceiptDeliveryError::InvalidArrivalTime(stored.message_id.clone())
                })?;
            ReceiptKind::Delivered { arrived_at }
        }
        InboxDecision::Refused { reason } => {
            let reason = match reason {
                InboxRefusalReason::SessionClosed => MessageRefusal::SessionClosed,
                InboxRefusalReason::UnknownSession => MessageRefusal::UnknownSession,
                InboxRefusalReason::AmbiguousSession => MessageRefusal::AmbiguousSession,
            };
            ReceiptKind::Refused { reason }
        }
    };
    Ok(Receipt {
        message_id: stored.message_id,
        kind,
        target_generation: stored
            .target_generation
            .and_then(|value| central_link_protocol::AttachmentGeneration::try_from(value).ok()),
    })
}
