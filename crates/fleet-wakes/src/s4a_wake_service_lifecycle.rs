//! Send, cancel, pause and resume: admission through `admit_wake`, every lifecycle step
//! through the wake machine, and each change written with its event in the same transaction.
use super::{S4aWakeService, WriteResult, central_fault};
use crate::s4a_delivery_machine::{DeliveryEvent, WakeDeliveryMachine};
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_wake_errors::{Refusal, from_domain};
use crate::s4a_wake_machine::{WakeEffect, WakeEvent, WakeMachine};
use crate::s4a_wake_model::{
    OnExistingWake, SavedWakeMessage, TrackedWake, WakeAdmissionRequest, WakeCaller, mint,
};
use crate::s4a_wake_repository::WakeEventRow;
use crate::s4a_wake_rules::{WakeSlotHolder, admit_wake};
use crate::s4a_wake_store_rows::WakeRecord;
use crate::s4a_wake_views::cancel_outcome;
use central_engine_model::{Context, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::ChangeId;
use workspace_model::automation_timing::{DeliveryId, WakeState};
use workspace_model::s4a_wake_wire::{
    OnExistingWake as WireOnExisting, WakeAnswer, WakeErrorCode, WakeFieldName, WakeNextAction,
    WakeOperation, WakeResult,
};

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
    pub(super) async fn send(
        &mut self,
        caller: &WakeCaller,
        operation: &WakeOperation,
        context: &mut Context<'_>,
    ) -> WriteResult {
        let WakeOperation::Send {
            operation_id,
            target,
            timing,
            expiry,
            text,
            delivery_mode,
            generation_guard,
            on_existing,
        } = operation
        else {
            return Err(corrupt("s4a wake send routed wrongly"));
        };
        let failed =
            |refusal: Refusal| -> WriteResult { Ok(WakeResult::Failed(refusal.about(operation)?)) };
        let Some(live_session) = self.repository.live_session(target).await? else {
            return failed(Refusal::target_not_found());
        };
        if generation_guard
            .as_ref()
            .is_some_and(|guard| guard.as_str() != live_session)
        {
            return failed(Refusal::invalid(
                WakeErrorCode::InvalidField,
                WakeFieldName::GenerationGuard,
                WakeNextAction::FixRequest,
            ));
        }
        let slot = self.repository.slot_holder(target).await?;
        let holder = slot
            .as_ref()
            .and_then(|record| WakeSlotHolder::of(&record.wake));
        let request = WakeAdmissionRequest {
            caller: caller.clone(),
            message: SavedWakeMessage {
                target: target.clone(),
                text: text.clone(),
                delivery: *delivery_mode,
                generation_guard: generation_guard.clone(),
            },
            timing: timing.clone(),
            expiry: expiry.clone(),
            on_existing: match on_existing {
                WireOnExisting::Refuse => OnExistingWake::Refuse,
                WireOnExisting::Replace => OnExistingWake::Replace,
            },
        };
        let admission = match admit_wake(request, holder.as_ref(), context) {
            Ok(admission) => admission,
            Err(refusal) => {
                if let Some(fault) = central_fault(&refusal) {
                    return Err(fault);
                }
                return failed(from_domain(&refusal));
            }
        };
        let new_wake_id = admission.wake.definition.wake_id.clone();
        if let Some(replaced) = &admission.replaces {
            let Some(prior) = slot.filter(|record| &record.wake.definition.wake_id == replaced)
            else {
                return Err(corrupt("automation_wakes.target"));
            };
            let event = WakeEvent::Replace {
                by: caller.clone(),
                replacement: new_wake_id.clone(),
            };
            match WakeMachine::transition(&prior.wake, event, context) {
                Ok((next, effects)) => {
                    self.stop_deliveries(&effects, context).await?;
                    self.record_change(
                        &prior,
                        next,
                        "replaced",
                        context,
                        json!({
                            "operationId": operation_id,
                            "replacement": new_wake_id,
                        }),
                    )
                    .await?;
                }
                Err(error) => return self.transition_refused(operation, &prior.wake, error),
            }
        }
        let change_id = self.mint_change(context)?;
        let record = WakeRecord {
            wake: admission.wake,
            latest_change_id: change_id.clone(),
            updated_at: context.now,
        };
        self.repository.insert_wake(&record).await?;
        self.repository
            .record_event(WakeEventRow {
                event_id: &change_id,
                wake_id: &new_wake_id,
                kind: "created",
                payload: &json!({ "operationId": operation_id }),
                at: context.now,
            })
            .await?;
        let definition = &record.wake.definition;
        Ok(WakeResult::Answered(WakeAnswer::Created {
            wake_id: new_wake_id,
            operation_id: operation_id.clone(),
            delivery_mode: definition.message.delivery,
            timing: definition.timing.clone(),
            next_due_at: definition.first_due_at,
            expires_at: definition.expires_at,
            replaced_wake_id: admission.replaces,
        }))
    }

    pub(super) async fn lifecycle(
        &mut self,
        caller: &WakeCaller,
        operation: &WakeOperation,
        context: &mut Context<'_>,
    ) -> WriteResult {
        let (operation_id, wake_id, expected, event, kind) = match operation {
            WakeOperation::Cancel {
                operation_id,
                wake_id,
                expected_change_id,
            } => (
                operation_id,
                wake_id,
                expected_change_id,
                WakeEvent::Cancel { by: caller.clone() },
                "cancelled",
            ),
            WakeOperation::Pause {
                operation_id,
                wake_id,
                expected_change_id,
            } => (
                operation_id,
                wake_id,
                expected_change_id,
                WakeEvent::Pause { by: caller.clone() },
                "paused",
            ),
            WakeOperation::Resume {
                operation_id,
                wake_id,
                expected_change_id,
            } => (
                operation_id,
                wake_id,
                expected_change_id,
                WakeEvent::Resume { by: caller.clone() },
                "resumed",
            ),
            WakeOperation::Send { .. }
            | WakeOperation::List { .. }
            | WakeOperation::Show { .. }
            | WakeOperation::DeliveryList { .. }
            | WakeOperation::DeliveryShow { .. }
            | WakeOperation::DeliveryReconcile { .. }
            | WakeOperation::DeliveryDiscard { .. }
            | WakeOperation::OperationShow { .. } => {
                return Err(corrupt("s4a wake lifecycle routed wrongly"));
            }
        };
        let failed =
            |refusal: Refusal| -> WriteResult { Ok(WakeResult::Failed(refusal.about(operation)?)) };
        let prior = match self.visible_wake(caller, wake_id).await? {
            Ok(record) => record,
            Err(refusal) => return failed(refusal),
        };
        if expected
            .as_ref()
            .is_some_and(|expected| expected != &prior.latest_change_id)
        {
            return failed(Refusal::change_moved());
        }
        let past_end =
            prior.wake.state.holds_slot() && context.now >= prior.wake.definition.expires_at;
        if past_end && !matches!(event, WakeEvent::Cancel { .. }) {
            // The wake has reached its end; the end-time alarm finishes it. Nothing changes.
            return failed(from_domain(
                &crate::s4a_wake_model::WakeRefusal::WakeExpired,
            ));
        }
        let (next, effects) = match WakeMachine::transition(&prior.wake, event, context) {
            Ok(step) => step,
            Err(error) => return self.transition_refused(operation, &prior.wake, error),
        };
        let Some(report) = effects.iter().find_map(|effect| match effect {
            WakeEffect::Report(report) => Some(report.clone()),
            WakeEffect::CreateDelivery(_)
            | WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_) => None,
        }) else {
            return Err(corrupt("s4a wake lifecycle without a report"));
        };
        if next != prior.wake {
            self.stop_deliveries(&effects, context).await?;
            self.record_change(
                &prior,
                next.clone(),
                kind,
                context,
                json!({
                    "operationId": operation_id,
                }),
            )
            .await?;
        }
        let answer = match operation {
            WakeOperation::Cancel { .. } => WakeAnswer::Cancelled {
                operation_id: operation_id.clone(),
                wake_id: wake_id.clone(),
                delivery_outcome: cancel_outcome(report.delivery),
            },
            WakeOperation::Pause { .. } => WakeAnswer::Paused {
                operation_id: operation_id.clone(),
                wake_id: wake_id.clone(),
            },
            WakeOperation::Resume { .. } => WakeAnswer::Resumed {
                operation_id: operation_id.clone(),
                wake_id: wake_id.clone(),
                next_due_at: next.next_due_at,
            },
            WakeOperation::Send { .. }
            | WakeOperation::List { .. }
            | WakeOperation::Show { .. }
            | WakeOperation::DeliveryList { .. }
            | WakeOperation::DeliveryShow { .. }
            | WakeOperation::DeliveryReconcile { .. }
            | WakeOperation::DeliveryDiscard { .. }
            | WakeOperation::OperationShow { .. } => {
                return Err(corrupt("s4a wake lifecycle routed wrongly"));
            }
        };
        Ok(WakeResult::Answered(answer))
    }

    /// Writes `next` over `prior` under a fresh change id, with its event.
    pub(crate) async fn record_change(
        &mut self,
        prior: &WakeRecord,
        next: TrackedWake,
        kind: &'static str,
        context: &mut Context<'_>,
        payload: serde_json::Value,
    ) -> Result<WakeRecord, StoreFailure> {
        let change_id = self.mint_change(context)?;
        let record = WakeRecord {
            wake: next,
            latest_change_id: change_id.clone(),
            updated_at: context.now.max(prior.updated_at),
        };
        self.repository.update_wake(prior, &record).await?;
        self.repository
            .record_event(WakeEventRow {
                event_id: &change_id,
                wake_id: &record.wake.definition.wake_id,
                kind,
                payload: &payload,
                at: record.updated_at,
            })
            .await?;
        Ok(record)
    }

    /// Feeds `WakePausedOrCancelled` to each delivery the wake machine stopped.
    async fn stop_deliveries(
        &mut self,
        effects: &[WakeEffect],
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        for effect in effects {
            let WakeEffect::StopDelivery { delivery_id } = effect else {
                continue;
            };
            let prior = self.stored_delivery(delivery_id).await?;
            match WakeDeliveryMachine::transition(
                &prior.delivery,
                DeliveryEvent::WakePausedOrCancelled,
                context,
            ) {
                Ok((delivery, _)) => {
                    let next = DeliveryRecord {
                        delivery,
                        updated_at: context.now.max(prior.updated_at),
                        ..prior.clone()
                    };
                    self.repository.update_delivery(&prior, &next).await?;
                }
                // An ended delivery has nothing left to stop.
                Err(TransitionError::Stale) => {}
                Err(TransitionError::Domain(_) | TransitionError::NotAllowed { .. }) => {
                    return Err(corrupt("automation_wake_deliveries.state"));
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn stored_delivery(
        &mut self,
        delivery_id: &DeliveryId,
    ) -> Result<DeliveryRecord, StoreFailure> {
        let Some(stored) = self.repository.delivery(delivery_id).await? else {
            return Err(corrupt("automation_wakes.delivery_link_json"));
        };
        let wake_id = stored
            .wake_id
            .parse()
            .map_err(|_| corrupt("automation_wake_deliveries.wake_id"))?;
        let Some(wake) = self.repository.wake(&wake_id).await? else {
            return Err(corrupt("automation_wake_deliveries.wake_id"));
        };
        stored.decode(&wake.wake.definition.creator)
    }

    pub(crate) fn mint_change(&self, context: &mut Context<'_>) -> Result<ChangeId, StoreFailure> {
        mint(context.ids).map_err(|refusal| {
            central_fault(&refusal).unwrap_or_else(|| corrupt("injected change identifier"))
        })
    }

    fn transition_refused(
        &self,
        operation: &WakeOperation,
        wake: &TrackedWake,
        error: TransitionError<crate::s4a_wake_model::WakeRefusal>,
    ) -> WriteResult {
        let refusal = match error {
            TransitionError::Domain(refusal) => {
                if let Some(fault) = central_fault(&refusal) {
                    return Err(fault);
                }
                from_domain(&refusal)
            }
            TransitionError::Stale | TransitionError::NotAllowed { .. } => {
                Refusal::wake_state(wake.state, WakeState::Active)
            }
        };
        Ok(WakeResult::Failed(refusal.about(operation)?))
    }
}
