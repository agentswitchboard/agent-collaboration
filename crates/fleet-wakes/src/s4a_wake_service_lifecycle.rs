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
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, ChangeId};
use workspace_model::automation_timing::{DeliveryId, WakeState};
use workspace_model::s4a_wake_wire::{
    OnExistingWake as WireOnExisting, WakeAnswer, WakeErrorCode, WakeFieldName,
    WakeLifecycleCommand, WakeNextAction, WakeOperation, WakeResult,
};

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
    pub(super) async fn send(
        &mut self,
        caller: &WakeCaller,
        operation: &WakeOperation,
        context: &mut Context<'_>,
        live_recipient: &CentralSessionId,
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
        if generation_guard
            .as_ref()
            .is_some_and(|guard| guard.as_str() != live_recipient.as_str())
        {
            return failed(Refusal::invalid(
                WakeErrorCode::InvalidField,
                WakeFieldName::GenerationGuard,
                WakeNextAction::FixRequest,
            ));
        }
        let slot = self.repository.slot_holder(live_recipient).await?;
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
                    self.stop_deliveries(&prior, &effects, context).await?;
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
            target_central_session_id: Some(live_recipient.clone()),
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
        let (operation_id, wake_id, expected, event, kind, requested) = match operation {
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
                WakeLifecycleCommand::Cancel,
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
                WakeLifecycleCommand::Pause,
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
                WakeLifecycleCommand::Resume,
            ),
            WakeOperation::Send { .. }
            | WakeOperation::List { .. }
            | WakeOperation::Show { .. }
            | WakeOperation::DeliveryList { .. }
            | WakeOperation::DeliveryShow { .. }
            | WakeOperation::DeliveryReconcile { .. }
            | WakeOperation::DeliveryDiscard { .. }
            | WakeOperation::RetryDelivery { .. }
            | WakeOperation::DiscardDelivery { .. }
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
        // A wake still holding its slot at or past its end finishes on its time limit inside the
        // machine, whichever command arrives, as the end-time alarm would have finished it.
        let past_end =
            prior.wake.state.holds_slot() && context.now >= prior.wake.definition.expires_at;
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
        // A paused wake whose last occurrence went by while it was paused has nothing left to
        // resume: the machine finishes it. Either way the command did not do what it asked,
        // and the recorded answer says what Central did instead.
        let finished_by_command = !past_end
            && prior.wake.state.holds_slot()
            && matches!(next.state, WakeState::Finished { .. });
        let kind = if past_end {
            "time_limit"
        } else if finished_by_command {
            "finished"
        } else {
            kind
        };
        let mut latest_change_id = prior.latest_change_id.clone();
        if next != prior.wake {
            self.stop_deliveries(&prior, &effects, context).await?;
            latest_change_id = self
                .record_change(
                    &prior,
                    next.clone(),
                    kind,
                    context,
                    json!({
                        "operationId": operation_id,
                    }),
                )
                .await?
                .latest_change_id;
        }
        if past_end || finished_by_command {
            let WakeState::Finished { reason } = next.state else {
                return Err(corrupt("s4a wake lifecycle finished without a reason"));
            };
            return Ok(WakeResult::Answered(WakeAnswer::Finished {
                operation_id: operation_id.clone(),
                requested,
                wake_id: wake_id.clone(),
                reason,
                latest_change_id,
                delivery_outcome: cancel_outcome(report.delivery),
            }));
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
            | WakeOperation::RetryDelivery { .. }
            | WakeOperation::DiscardDelivery { .. }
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
            target_central_session_id: prior.target_central_session_id.clone(),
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
        let definition = &record.wake.definition;
        if !self
            .changes
            .iter()
            .any(|change| change.wake_id == definition.wake_id)
        {
            let creator_machine = match &definition.creator {
                super::WakeCreator::Session { session } => Some(session.machine_id.clone()),
                super::WakeCreator::Owner { .. } => None,
            };
            self.changes.push(fleet_contracts::WakeChange {
                wake_id: definition.wake_id.clone(),
                creator_machine,
                target_machine: definition.message.target.machine_id.clone(),
            });
        }
        Ok(record)
    }

    /// Feeds `WakePausedOrCancelled` to each delivery the wake machine stopped. Every stopped
    /// delivery is first proven to be this wake's own linked delivery, for the occurrence its
    /// link names; a damaged link is corrupt and nothing is written.
    pub(super) async fn stop_deliveries(
        &mut self,
        wake: &WakeRecord,
        effects: &[WakeEffect],
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        let mut stopping = Vec::new();
        for effect in effects {
            let WakeEffect::StopDelivery { delivery_id } = effect else {
                continue;
            };
            stopping.push(self.linked_delivery(wake, delivery_id).await?);
        }
        for prior in stopping {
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

    /// The delivery `wake`'s link names, when it is that wake's delivery for that occurrence.
    async fn linked_delivery(
        &mut self,
        wake: &WakeRecord,
        delivery_id: &DeliveryId,
    ) -> Result<DeliveryRecord, StoreFailure> {
        let damaged = || corrupt("automation_wakes.delivery_link_json");
        let definition = &wake.wake.definition;
        let Some(link) = wake
            .wake
            .delivery
            .as_ref()
            .filter(|link| &link.delivery_id == delivery_id)
        else {
            return Err(damaged());
        };
        let Some(stored) = self.repository.delivery(delivery_id).await? else {
            return Err(damaged());
        };
        if stored.wake_id != definition.wake_id.as_str()
            || stored.occurrence_id != link.occurrence_id.as_str()
        {
            return Err(damaged());
        }
        let record = stored.decode(&definition.creator)?;
        let origin = &record.delivery.handoff.origin;
        if origin.wake_id != definition.wake_id || origin.occurrence_id != link.occurrence_id {
            return Err(damaged());
        }
        Ok(record)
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
