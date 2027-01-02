//! Recover retired or uncertain deliveries through the delivery machine. A reconcile
//! settles an uncertain delivery only from evidence of the session's own hand-over in
//! Central's mail store: the Router's completed hand-over (`seen`) or its refusal on the
//! session's behalf (`failed`). Inbox custody (`delivered`), a queued offer, an offer Central
//! expired, and a missing message prove neither, so the delivery stays uncertain. No caller
//! can mark a delivery delivered.
use super::{S4aWakeService, WriteResult, central_fault};
use crate::s4a_delivery_machine::{DeliveryEvent, DeliveryState, WakeDeliveryMachine};
use crate::s4a_delivery_rearm::rearm_retired_delivery;
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_handoff::{HandoffOutcome, HandoffReceipt, PermanentFailure, TemporaryFailure};
use crate::s4a_wake_errors::{Refusal, from_domain};
use crate::s4a_wake_machine::{WakeEvent, WakeMachine};
use crate::s4a_wake_model::WakeCaller;
use crate::s4a_wake_repository::evidence_time;
use crate::s4a_wake_store_rows::WakeRecord;
use crate::s4a_wake_views::delivery_state;
use central_engine_model::{Context, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_model::automation_timing::DeliveryId;
use workspace_model::central_mail::MessageRefusal;
use workspace_model::s4a_wake_wire::{
    DeliveryEvidence, DeliveryReconciliation, WakeAnswer, WakeDeliveryState, WakeDeliveryView,
    WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeFieldName, WakeNextAction, WakeOperation,
    WakePageLimit, WakeResult,
};

/// The reason the mail owner records when Central expires an unanswered offer.
pub(super) const EXPIRED_24_HOURS: &str = "expired24Hours";

/// What Central's mail store proves about the session's hand-over of one message.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum SessionEvidence {
    /// The Router completed the hand-over: the session accepted the message.
    Accepted(central_engine_model::EngineTime),
    /// The Router refused the message on the session's behalf; the session never had it.
    Refused(MessageRefusal),
    /// Nothing proves acceptance or refusal.
    Missing,
}

/// The delivery outcome a Router's refusal stands for. A session no Router owns is gone; a
/// refusal a later hand-off may not meet again (an ambiguous owner, a session in a turn it
/// cannot be steered into) is known not submitted, for a reason that may pass.
pub(super) fn refusal_outcome(refusal: MessageRefusal) -> HandoffOutcome {
    match refusal {
        MessageRefusal::SessionClosed => HandoffOutcome::PermanentFailure {
            reason: PermanentFailure::SessionClosed,
        },
        MessageRefusal::UnknownSession => HandoffOutcome::PermanentFailure {
            reason: PermanentFailure::SessionGone,
        },
        MessageRefusal::AmbiguousSession | MessageRefusal::CannotSteer => {
            HandoffOutcome::KnownNotSubmitted {
                reason: TemporaryFailure::RetryableRefusal,
            }
        }
    }
}

impl<Transaction: CentralTransaction> S4aWakeService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// List the organization's retired deliveries only. Each page records display
    /// damage without making another delivery unavailable for recovery.
    pub async fn list_retired_deliveries(
        &mut self,
        caller: &WakeCaller,
        limit: WakePageLimit,
        after: Option<&DeliveryId>,
    ) -> Result<(Vec<WakeDeliveryView>, Option<DeliveryId>, u32), StoreFailure> {
        if !caller.is_owner() {
            return Err(StoreFailure::Unavailable);
        }
        let limit = usize::from(limit.get());
        let mut cursor = after.map_or("", DeliveryId::as_str).to_owned();
        let mut unreadable = fleet_runtime_ports::SkippedStoredRows::default();
        let mut page: Vec<WakeDeliveryView> = Vec::with_capacity(limit);
        loop {
            let fetch = limit + 1 - page.len();
            let rows = self
                .repository
                .retired_deliveries(
                    &cursor,
                    i64::try_from(fetch).map_err(|_| StoreFailure::Unavailable)?,
                )
                .await?;
            let exhausted = rows.len() < fetch;
            for row in rows {
                if page.len() == limit {
                    let next = page.last().map(|item| item.delivery_id.clone());
                    return Ok((
                        page,
                        next,
                        u32::try_from(unreadable.count()).map_err(|_| StoreFailure::Unavailable)?,
                    ));
                }
                if let Some(view) = unreadable.readable(&row.delivery_id, row.view)? {
                    page.push(view);
                }
                cursor = row.delivery_id;
            }
            if exhausted {
                return Ok((
                    page,
                    None,
                    u32::try_from(unreadable.count()).map_err(|_| StoreFailure::Unavailable)?,
                ));
            }
        }
    }

    pub(super) async fn delivery_write(
        &mut self,
        caller: &WakeCaller,
        operation: &WakeOperation,
        context: &mut Context<'_>,
    ) -> WriteResult {
        let (operation_id, delivery_id) = match operation {
            WakeOperation::DeliveryReconcile {
                operation_id,
                delivery_id,
            }
            | WakeOperation::RetryDelivery {
                operation_id,
                delivery_id,
            }
            | WakeOperation::DiscardDelivery {
                operation_id,
                delivery_id,
            }
            | WakeOperation::DeliveryDiscard {
                operation_id,
                delivery_id,
            } => (operation_id, delivery_id),
            WakeOperation::Send { .. }
            | WakeOperation::List { .. }
            | WakeOperation::Show { .. }
            | WakeOperation::Cancel { .. }
            | WakeOperation::Pause { .. }
            | WakeOperation::Resume { .. }
            | WakeOperation::DeliveryList { .. }
            | WakeOperation::DeliveryShow { .. }
            | WakeOperation::OperationShow { .. } => {
                return Err(corrupt("s4a delivery write routed wrongly"));
            }
        };
        let failed =
            |refusal: Refusal| -> WriteResult { Ok(WakeResult::Failed(refusal.about(operation)?)) };
        let (wake, prior) = match self.visible_delivery(caller, delivery_id).await? {
            Ok(found) => found,
            Err(refusal) => return failed(refusal),
        };
        if matches!(
            operation,
            WakeOperation::RetryDelivery { .. } | WakeOperation::DiscardDelivery { .. }
        ) {
            if !caller.is_owner_or_creator(&prior.delivery.creator) {
                return failed(Refusal::not_authorized(WakeFieldName::DeliveryId));
            }
            // Failed, discarded and retired deliveries all display as NotDelivered.
            // A lost race must not tell callers that any such delivery is eligible.
            let DeliveryState::Retired { attempt, .. } = prior.delivery.state else {
                return failed(Refusal {
                    code: WakeErrorCode::InvalidState,
                    stage: WakeErrorStage::Delivery,
                    class: WakeErrorClass::OperationConflict {},
                    next_action: WakeNextAction::RefreshThenDecide,
                    other_wake: None,
                });
            };
            if matches!(operation, WakeOperation::RetryDelivery { .. }) {
                let (next_wake, mut delivery) =
                    match rearm_retired_delivery(&wake.wake, &prior.delivery, caller, context) {
                        Ok(rearmed) => rearmed,
                        Err(TransitionError::Domain(refusal)) => {
                            return failed(from_domain(&refusal));
                        }
                        Err(TransitionError::Stale | TransitionError::NotAllowed { .. }) => {
                            return Err(corrupt("automation_wake_deliveries.state"));
                        }
                    };
                // Pending is an in-transaction hand-off. At the command boundary
                // publish an immediate retry so the engine performs that hand-off
                // even after a restart, allocating a fresh message for this attempt.
                delivery.state = DeliveryState::Retryable {
                    attempt,
                    next_retry_at: context.now,
                };
                let next = DeliveryRecord {
                    delivery,
                    updated_at: context.now.max(prior.updated_at),
                    ..prior.clone()
                };
                self.repository.update_delivery(&prior, &next).await?;
                self.record_change(
                    &wake,
                    next_wake,
                    "delivery_retry_scheduled",
                    context,
                    json!({"operationId": operation_id, "deliveryId": delivery_id}),
                )
                .await?;
                return Ok(WakeResult::Answered(WakeAnswer::DeliveryRetryScheduled {
                    operation_id: operation_id.clone(),
                    delivery_id: delivery_id.clone(),
                }));
            }
        }
        let reconciling = matches!(operation, WakeOperation::DeliveryReconcile { .. });
        // An offer Central expired before the delivery heard of it, or one the Router holds
        // whose hand-over never came back, makes the delivery uncertain here, so a reconcile
        // never stays stuck behind a step that did not run or an answer that never came.
        let (wake, prior) = if reconciling {
            self.settle_unheard_offer(wake, prior, context).await?
        } else {
            (wake, prior)
        };
        let current = delivery_state(prior.delivery.state.wake_view());
        let (event, evidence) = if reconciling {
            let DeliveryState::Uncertain { attempt, .. } = prior.delivery.state else {
                return failed(Refusal::delivery_state(
                    WakeErrorCode::InvalidState,
                    current,
                    WakeDeliveryState::Uncertain,
                ));
            };
            let (outcome, evidence) = match self.session_evidence(&prior).await? {
                SessionEvidence::Accepted(accepted_at) => (
                    Some(HandoffOutcome::Accepted {
                        receipt: HandoffReceipt {
                            message_id: prior.delivery.handoff.message_id.clone(),
                            accepted_at,
                        },
                    }),
                    DeliveryEvidence::AcceptedBySession { accepted_at },
                ),
                SessionEvidence::Refused(refusal) => (
                    Some(refusal_outcome(refusal)),
                    DeliveryEvidence::NotDelivered {},
                ),
                SessionEvidence::Missing => (None, DeliveryEvidence::NoEvidence {}),
            };
            (
                outcome.map(|outcome| DeliveryEvent::Reconciled { attempt, outcome }),
                Some(evidence),
            )
        } else {
            let event = match prior.delivery.state {
                DeliveryState::Uncertain { .. } => DeliveryEvent::DiscardedBy(caller.clone()),
                DeliveryState::Retired { .. } => DeliveryEvent::AdminDiscard(caller.clone()),
                DeliveryState::Pending { .. }
                | DeliveryState::Dispatching { .. }
                | DeliveryState::Retryable { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Discarded { .. } => {
                    return failed(Refusal::delivery_state(
                        WakeErrorCode::InvalidState,
                        current,
                        WakeDeliveryState::Uncertain,
                    ));
                }
            };
            (Some(event), None)
        };
        let after = match event {
            None => prior.clone(),
            Some(event) => match WakeDeliveryMachine::transition(&prior.delivery, event, context) {
                Ok((delivery, _)) => {
                    let next = DeliveryRecord {
                        delivery,
                        updated_at: context.now.max(prior.updated_at),
                        ..prior.clone()
                    };
                    self.repository.update_delivery(&prior, &next).await?;
                    self.follow_delivery(&wake, &next, reconciling, operation_id, context)
                        .await?;
                    next
                }
                Err(TransitionError::Domain(refusal)) => {
                    if let Some(fault) = central_fault(&refusal) {
                        return Err(fault);
                    }
                    // A refused delivery change names the delivery the caller may not touch.
                    let refusal = if refusal == crate::s4a_wake_model::WakeRefusal::NotAuthorized {
                        Refusal::not_authorized(WakeFieldName::DeliveryId)
                    } else {
                        from_domain(&refusal)
                    };
                    return failed(refusal);
                }
                Err(TransitionError::Stale | TransitionError::NotAllowed { .. }) => {
                    return failed(Refusal::delivery_state(
                        WakeErrorCode::InvalidState,
                        current,
                        WakeDeliveryState::Uncertain,
                    ));
                }
            },
        };
        let state = delivery_state(after.delivery.state.wake_view());
        let answer = match evidence {
            Some(evidence) => WakeAnswer::DeliveryReconciled(
                DeliveryReconciliation::new(
                    operation_id.clone(),
                    delivery_id.clone(),
                    evidence,
                    state,
                )
                .and_then(|mut answer| {
                    answer.set_failure_reason(after.delivery.state.wake_view().failure_reason())?;
                    Ok(answer)
                })
                .map_err(|_| corrupt("automation_wake_deliveries.state_json"))?,
            ),
            None if matches!(operation, WakeOperation::DiscardDelivery { .. }) => {
                WakeAnswer::RetiredDeliveryDiscarded {
                    operation_id: operation_id.clone(),
                    delivery_id: delivery_id.clone(),
                }
            }
            None => WakeAnswer::DeliveryDiscarded {
                operation_id: operation_id.clone(),
                delivery_id: delivery_id.clone(),
                possibly_delivered: matches!(
                    after.delivery.state,
                    DeliveryState::Discarded {
                        possibly_delivered: true
                    }
                ),
            },
        };
        Ok(WakeResult::Answered(answer))
    }

    /// Shows the wake its latest delivery's new state, and records the change.
    async fn follow_delivery(
        &mut self,
        wake: &WakeRecord,
        delivery: &DeliveryRecord,
        reconciling: bool,
        operation_id: &workspace_model::s4a_wake_wire::OperationId,
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        let kind = if reconciling {
            "delivery_reconciled"
        } else {
            "delivery_discarded"
        };
        let payload = json!({
            "operationId": operation_id,
            "deliveryId": delivery.delivery.delivery_id,
        });
        let event = WakeEvent::DeliveryChanged {
            delivery_id: delivery.delivery.delivery_id.clone(),
            view: delivery.delivery.state.wake_view(),
        };
        let next = match WakeMachine::transition(&wake.wake, event, context) {
            Ok((next, _)) => next,
            // An older delivery than the wake's latest leaves the wake as it is.
            Err(TransitionError::Stale) => wake.wake.clone(),
            Err(TransitionError::Domain(_) | TransitionError::NotAllowed { .. }) => {
                return Err(corrupt("automation_wakes.delivery_link_json"));
            }
        };
        self.record_change(wake, next, kind, context, payload)
            .await?;
        Ok(())
    }

    /// What the mail store proves about the session's hand-over of the delivery's message.
    async fn session_evidence(
        &mut self,
        delivery: &DeliveryRecord,
    ) -> Result<SessionEvidence, StoreFailure> {
        let message_id = delivery.delivery.handoff.message_id.as_str().to_owned();
        // No message: the hand-off's result was lost before Central's mail owner saw it, or
        // after; its absence proves nothing either way.
        let Some(mail) = self.repository.mail_evidence(&message_id).await? else {
            return Ok(SessionEvidence::Missing);
        };
        if mail.message_kind != "wake" {
            return Err(corrupt("mail_messages.message_kind"));
        }
        let state = mail.state.as_str();
        let reason = mail.failure_reason.as_deref();
        Ok(match (state, reason, mail.seen_completed_at.as_deref()) {
            ("seen", None, Some(completed_at)) => SessionEvidence::Accepted(evidence_time(
                completed_at,
                "mail_messages.seen_completed_at",
            )?),
            ("failed", Some(reason), None) => SessionEvidence::Refused(
                serde_json::from_value(serde_json::Value::String(reason.to_owned()))
                    .map_err(|_| corrupt("mail_messages.failure_reason"))?,
            ),
            // `delivered` is the Router's inbox custody, saved before any session takes the
            // message; an expired offer may have reached the Router with its receipt lost.
            ("queued" | "delivered" | "cancelled", None, None)
            | ("cancelled", Some(EXPIRED_24_HOURS), None) => SessionEvidence::Missing,
            _ => return Err(corrupt("mail_messages.state")),
        })
    }
}
