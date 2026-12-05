//! Central's engine work on a due S4a wake: it fires its occurrence or reaches its end. Each
//! runs inside the transaction the host lent for that one due row; a hand-off's wake mail
//! message is queued in the same transaction through the mail owner's planner, so the delivery
//! and its offer commit together. A due row that no longer matches its wake is repaired in the
//! same transaction, so it never stays armed.
use super::S4aWakeService;
use super::central_fault;
use super::handoff::DeliveryPorts;
use crate::s4a_delivery_machine::WakeDelivery;
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_wake_machine::{WakeEffect, WakeEvent, WakeMachine};
use crate::s4a_wake_model::{TrackedWake, WakeRefusal};
use crate::s4a_wake_store_rows::WakeRecord;
use central_engine_model::{Context, EngineTime, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_contracts::MailDeliveryReady;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde_json::json;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::WakeId;
use workspace_model::automation_timing::{FinishReason, WakeState};

/// What one due S4a row did.
#[derive(Debug, Eq, PartialEq)]
pub enum S4aDueResult {
    /// The row no longer stands for the stored wake or delivery; its due entry was repaired to
    /// match the owner and nothing else was written.
    Stale,
    /// The change was written. `offered` names a wake mail message queued for the Router;
    /// `fired` says the wake fired an occurrence as a new delivery.
    Applied {
        offered: Option<MailDeliveryReady>,
        fired: bool,
    },
}

pub(super) fn machine_fault(error: TransitionError<WakeRefusal>, column: &str) -> StoreFailure {
    match error {
        TransitionError::Domain(refusal) => {
            central_fault(&refusal).unwrap_or_else(|| corrupt(column))
        }
        TransitionError::Stale | TransitionError::NotAllowed { .. } => corrupt(column),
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
    /// The wake's due row at `occurrence` went off. The wake fires that occurrence, or finishes
    /// on its time limit when the row stood for its end. A first delivery is handed off as
    /// attempt 1 at once; an occurrence that finds the latest delivery still open only extends
    /// what that delivery covers, on the wake and on the delivery alike.
    pub async fn fire_due_wake(
        &mut self,
        wake_id: &WakeId,
        occurrence: EngineTime,
        ports: DeliveryPorts<'_>,
        context: &mut Context<'_>,
    ) -> Result<S4aDueResult, StoreFailure> {
        let Some(prior) = self.repository.wake(wake_id).await? else {
            self.repository
                .remove_wake_due(wake_id, context.now)
                .await?;
            return Ok(S4aDueResult::Stale);
        };
        // A row is read by its effective due time, which a damaged or stale entry can hold
        // before its occurrence: whatever the time, a row that does not stand for the wake as
        // it is now, or that is not due yet, is re-published from the wake.
        if WakeMachine::next_due(&prior.wake) != Some(occurrence) || context.now < occurrence {
            return self.repair_wake_due(&prior.wake, context.now).await;
        }
        let event = if occurrence >= prior.wake.definition.expires_at {
            WakeEvent::EndTimeReached
        } else {
            WakeEvent::DueReached { occurrence }
        };
        let (mut next, effects) = match WakeMachine::transition(&prior.wake, event, context) {
            Ok(step) => step,
            Err(TransitionError::Stale) => {
                return self.repair_wake_due(&prior.wake, context.now).await;
            }
            Err(error) => return Err(machine_fault(error, "automation_wakes.state")),
        };
        self.stop_deliveries(&prior, &effects, context).await?;
        let created = effects.into_iter().find_map(|effect| match effect {
            WakeEffect::CreateDelivery(created) => Some(created),
            WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_)
            | WakeEffect::Report(_) => None,
        });
        let handed_off = match created {
            Some(created) => {
                let pending = WakeDelivery::pending(
                    created.delivery_id,
                    prior.wake.definition.creator.clone(),
                    created.handoff,
                );
                let handed_off = self
                    .hand_off(
                        &pending,
                        prior.target_central_session_id.as_ref(),
                        1,
                        ports,
                        context,
                    )
                    .await?;
                next = super::engine_due::show_delivery(&next, &handed_off.delivery, context)?;
                Some(handed_off)
            }
            None => None,
        };
        let kind = match (next.state, &handed_off) {
            (
                WakeState::Finished {
                    reason: FinishReason::TimeLimit,
                },
                _,
            ) => "time_limit",
            (_, Some(_)) => "fired",
            (WakeState::Finished { .. }, None) => "finished",
            (WakeState::Active | WakeState::Paused | WakeState::Cancelled, None) => {
                "occurrence_covered"
            }
        };
        let record = self
            .record_change(
                &prior,
                next,
                kind,
                context,
                json!({ "occurrence": occurrence }),
            )
            .await?;
        let Some(handed_off) = handed_off else {
            self.cover_open_delivery(&prior, &record, context.now)
                .await?;
            return Ok(S4aDueResult::Applied {
                offered: None,
                fired: false,
            });
        };
        let Some(link) = &record.wake.delivery else {
            return Err(corrupt("automation_wakes.delivery_link_json"));
        };
        // The offer is queued first, so the delivery's due entry is published at its window.
        let offered = match &handed_off.offer {
            Some(request) => Some(
                self.queue_offer(request, ports.plan_offer, context.now)
                    .await?,
            ),
            None => None,
        };
        self.repository
            .insert_delivery(&DeliveryRecord {
                delivery: handed_off.delivery,
                covered_through_at: link.covered_through_at,
                created_at: context.now,
                updated_at: context.now,
            })
            .await?;
        Ok(S4aDueResult::Applied {
            offered,
            fired: true,
        })
    }

    /// The wake's due row named a time the wake no longer has: the entry is re-published from
    /// the wake as it is, and nothing fires.
    async fn repair_wake_due(
        &mut self,
        wake: &TrackedWake,
        now: EngineTime,
    ) -> Result<S4aDueResult, StoreFailure> {
        self.repository.resync_wake_due(wake, now).await?;
        Ok(S4aDueResult::Stale)
    }

    /// A later tick collapsed into the wake's open delivery: the delivery row covers the same
    /// ticks the wake's link now says it covers.
    async fn cover_open_delivery(
        &mut self,
        prior: &WakeRecord,
        next: &WakeRecord,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        let (Some(before), Some(after)) = (&prior.wake.delivery, &next.wake.delivery) else {
            return Ok(());
        };
        if before.delivery_id != after.delivery_id
            || before.covered_through_at == after.covered_through_at
        {
            return Ok(());
        }
        let Some(stored) = self.repository.delivery(&after.delivery_id).await? else {
            return Err(corrupt("automation_wakes.delivery_link_json"));
        };
        let delivery = stored.decode(&next.wake.definition.creator)?;
        // The link must name a delivery this wake made for this very occurrence: a damaged
        // link that points at another wake's delivery must never rewrite that neighbour.
        let origin = &delivery.delivery.handoff.origin;
        if origin.wake_id != next.wake.definition.wake_id
            || origin.occurrence_id != after.occurrence_id
            || delivery.delivery.delivery_id != after.delivery_id
        {
            return Err(corrupt("automation_wakes.delivery_link_json"));
        }
        let covered = DeliveryRecord {
            covered_through_at: after.covered_through_at,
            updated_at: now.max(delivery.updated_at),
            ..delivery.clone()
        };
        self.repository.update_delivery(&delivery, &covered).await
    }
}
