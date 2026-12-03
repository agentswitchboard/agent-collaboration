//! Keeps the Engine due table in step with every S4a wake and delivery write, in the same lent
//! transaction. A wake is due at its machine's next due time: its next occurrence, or its end
//! when that comes first, and a paused wake at its end. A delivery is due while its single
//! retry waits, and while its hand-off waits under a queued offer, at that offer's window end.
//! A row with nothing due has no entry. When the due time moves, the attempt
//! history kept for the old time is cleared, so a failure charged to one occurrence never delays
//! the next.
use crate::s4a_delivery_machine::{DeliveryState, WakeDelivery, WakeDeliveryMachine};
use crate::s4a_wake_machine::WakeMachine;
use crate::s4a_wake_model::TrackedWake;
use central_engine_model::{EngineTime, InstanceKey, Machine};
use central_storage::StoreFailure;
use fleet_engine::{
    DueItemKey, DueKind, DueOwnerTiming, DueTableChange, apply_due_table_change,
    apply_guarded_statements, plan_due_item_attempt_clear,
};
use fleet_lent_transaction::CentralTransaction;
use sqlx_core::{arguments::IntoArguments, database::Database, encode::Encode, types::Type};
use workspace_ids::WakeId;
use workspace_model::automation_timing::DeliveryId;

/// The due-table key of one S4a wake.
pub fn s4a_wake_due_key(wake_id: &WakeId) -> DueItemKey {
    DueItemKey {
        kind: DueKind::S4aWake,
        subject: InstanceKey(wake_id.as_str().to_owned()),
    }
}

/// The due-table key of one S4a wake delivery.
pub fn s4a_delivery_due_key(delivery_id: &DeliveryId) -> DueItemKey {
    DueItemKey {
        kind: DueKind::S4aWakeDelivery,
        subject: InstanceKey(delivery_id.as_str().to_owned()),
    }
}

/// Publish or remove `next`'s entry after a wake write. `prior` is the wake as it was read, or
/// `None` for a new wake.
pub(crate) async fn keep_wake_due<T: CentralTransaction>(
    transaction: &mut T,
    prior: Option<&TrackedWake>,
    next: &TrackedWake,
    changed_at: EngineTime,
) -> Result<(), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
{
    keep_due(
        transaction,
        s4a_wake_due_key(&next.definition.wake_id),
        prior.map(WakeMachine::next_due),
        WakeMachine::next_due(next),
        changed_at,
    )
    .await
}

/// When a delivery is due: its single retry while it waits for one, and the end of its queued
/// wake offer's window while a hand-off is in flight under an offer still queued, so a delivery
/// whose offer expired unanswered is found again even when the step after the expiry never
/// ran. `offer_window` is that window, read from the mail owner's row; a delivery the Router
/// holds, or one with no queued offer, has nothing due.
pub(crate) fn delivery_due(
    delivery: &WakeDelivery,
    offer_window: Option<EngineTime>,
) -> Option<EngineTime> {
    match delivery.state {
        DeliveryState::Dispatching { .. } => offer_window,
        DeliveryState::Pending { .. }
        | DeliveryState::Retryable { .. }
        | DeliveryState::Accepted { .. }
        | DeliveryState::Failed { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Uncertain { .. }
        | DeliveryState::Discarded { .. } => WakeDeliveryMachine::next_due(delivery),
    }
}

/// Publish or remove `next`'s entry after a delivery write. `prior_due` is when the delivery
/// was due as it was read, by `delivery_due` with its offer window then, or `None` for a new
/// delivery; `next_offer_window` is `next`'s unheard offer window. A write that leaves the due
/// time where it was, such as a later tick folded into a delivery in flight, keeps the attempt
/// history that time earned.
pub(crate) async fn keep_delivery_due<T: CentralTransaction>(
    transaction: &mut T,
    prior_due: Option<Option<EngineTime>>,
    next: &WakeDelivery,
    next_offer_window: Option<EngineTime>,
    changed_at: EngineTime,
) -> Result<(), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
{
    keep_due(
        transaction,
        s4a_delivery_due_key(&next.delivery_id),
        prior_due,
        delivery_due(next, next_offer_window),
        changed_at,
    )
    .await
}

async fn keep_due<T: CentralTransaction>(
    transaction: &mut T,
    key: DueItemKey,
    prior_due: Option<Option<EngineTime>>,
    next_due: Option<EngineTime>,
    changed_at: EngineTime,
) -> Result<(), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
{
    // A new row has no history; a row whose due time is unchanged keeps the history its
    // current due time earned.
    if prior_due.is_some_and(|prior| prior != next_due) {
        apply_guarded_statements(transaction, vec![plan_due_item_attempt_clear(&key)]).await?;
    }
    let change = match next_due {
        Some(at) => DueTableChange::PublishItem(DueOwnerTiming::at(key, at)?),
        None => DueTableChange::RemoveItem(key),
    };
    apply_due_table_change(transaction, &change, changed_at).await
}
