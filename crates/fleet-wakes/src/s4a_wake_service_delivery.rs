//! Reconcile and discard one delivery (R10, R15) through the delivery machine. A reconcile
//! settles an uncertain delivery only from what Central's own mail store holds for its
//! message; no caller can mark a delivery delivered.
use super::{S4aWakeService, WriteResult, central_fault};
use crate::s4a_delivery_machine::{DeliveryEvent, DeliveryState, WakeDeliveryMachine};
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_handoff::{HandoffOutcome, HandoffReceipt, TemporaryFailure};
use crate::s4a_wake_errors::{Refusal, from_domain};
use crate::s4a_wake_machine::{WakeEvent, WakeMachine};
use crate::s4a_wake_model::WakeCaller;
use crate::s4a_wake_repository::evidence_time;
use crate::s4a_wake_store_rows::WakeRecord;
use crate::s4a_wake_views::delivery_state;
use central_engine_model::{Context, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_model::s4a_wake_wire::{
    DeliveryEvidence, DeliveryReconciliation, WakeAnswer, WakeDeliveryState, WakeErrorCode,
    WakeFieldName, WakeOperation, WakeResult,
};

/// What Central's mail store says about one handed-off message.
enum MailFinding {
    Accepted(central_engine_model::EngineTime),
    NeverReached,
    StillQueued,
}

impl<Transaction: OrganizationTransaction> S4aWakeService<'_, Transaction>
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
        let current = delivery_state(prior.delivery.state.wake_view());
        let reconciling = matches!(operation, WakeOperation::DeliveryReconcile { .. });
        let (event, evidence) = if reconciling {
            let DeliveryState::Uncertain { attempt, .. } = prior.delivery.state else {
                return failed(Refusal::delivery_state(
                    WakeErrorCode::InvalidState,
                    current,
                    WakeDeliveryState::Uncertain,
                ));
            };
            let finding = self.mail_finding(&prior).await?;
            let (outcome, evidence) = match finding {
                MailFinding::Accepted(accepted_at) => (
                    Some(HandoffOutcome::Accepted {
                        receipt: HandoffReceipt {
                            message_id: prior.delivery.handoff.message_id.clone(),
                            accepted_at,
                        },
                    }),
                    DeliveryEvidence::AcceptedBySession { accepted_at },
                ),
                MailFinding::NeverReached => (
                    Some(HandoffOutcome::KnownNotSubmitted {
                        reason: TemporaryFailure::MachineNotConnected,
                    }),
                    DeliveryEvidence::NotDelivered {},
                ),
                MailFinding::StillQueued => (None, DeliveryEvidence::NoEvidence {}),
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
                .map_err(|_| corrupt("automation_wake_deliveries.state_json"))?,
            ),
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

    async fn mail_finding(
        &mut self,
        delivery: &DeliveryRecord,
    ) -> Result<MailFinding, StoreFailure> {
        let message_id = delivery.delivery.handoff.message_id.as_str().to_owned();
        let Some(mail) = self.repository.mail_evidence(&message_id).await? else {
            return Ok(MailFinding::NeverReached);
        };
        Ok(match mail.state.as_str() {
            "queued" => MailFinding::StillQueued,
            "delivered" | "seen" => MailFinding::Accepted(evidence_time(
                mail.delivered_arrived_at
                    .as_deref()
                    .unwrap_or(&mail.updated_at),
            )?),
            "expired" | "cancelled" | "failed" => MailFinding::NeverReached,
            _ => return Err(corrupt("mail_messages.state")),
        })
    }
}
