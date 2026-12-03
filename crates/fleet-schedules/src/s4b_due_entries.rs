#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Projects each schedule or run's next due time in its owner's transaction.

use central_engine_model::{EngineTime, InstanceKey, Machine};
use fleet_runtime_ports::workspace_decode_error::corrupt;

use crate::{ScheduleRunMachine, ScheduleRunRecord};
use central_storage::StoreFailure;
use fleet_engine::{
    DueItemKey, DueKind, DueOwnerTiming, DueTableChange, apply_due_table_change,
    apply_guarded_statements, plan_due_item_attempt_clear,
};
use fleet_lent_transaction::CentralTransaction;
use sqlx::{Database, Encode, IntoArguments, Type};

pub fn s4b_schedule_due_key(key: &str) -> DueItemKey {
    DueItemKey {
        kind: DueKind::S4bSchedule,
        subject: InstanceKey(key.to_owned()),
    }
}

pub fn s4b_run_due_key(key: &str) -> DueItemKey {
    DueItemKey {
        kind: DueKind::S4bScheduleRun,
        subject: InstanceKey(key.to_owned()),
    }
}

/// The engine indexes whole milliseconds. Arm at the first one that can
/// process the exact timeout recorded by the run machine.
pub(crate) fn projected_run_due(
    run: &ScheduleRunRecord,
) -> Result<Option<EngineTime>, StoreFailure> {
    ScheduleRunMachine::next_due(run)
        .map(|due| {
            let millis = due.timestamp_millis()
                + i64::from(!due.timestamp_subsec_nanos().is_multiple_of(1_000_000));
            EngineTime::from_timestamp_millis(millis)
                .ok_or_else(|| corrupt("schedule run due time"))
        })
        .transpose()
}

pub(crate) async fn keep_due<T: CentralTransaction>(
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
