//! A single step consumes its loan before Central can advance the matching wake.
use crate::{
    AdmittedReceiptStep, HeldWakeNotKnown, HeldWakeRefusal, SettledReceiptOutcome,
    WakeMailSettled,
    direct_store_writes::{DirectApplyFailure, DirectWriteOutcome, apply_checked_receipt},
};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::IdSource;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::MessageId;
use workspace_model::Timestamp;

pub struct AppliedReceiptItem {
    pub message_id: MessageId,
    pub outcome: SettledReceiptOutcome,
    pub settled_wake: Option<WakeMailSettled>,
    pub held_wake_refusal: Option<HeldWakeRefusal>,
    pub held_wake_not_known: Option<HeldWakeNotKnown>,
}

pub async fn apply_admitted_step<T: CentralTransaction>(
    step: AdmittedReceiptStep<'_, T>,
    ids: &dyn IdSource,
) -> Result<DirectWriteOutcome<AppliedReceiptItem>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let (tx, machine, enrollment, message_id, payload, time) =
        step.into_application_with_enrollment();
    let applying_time = Timestamp::from_timestamp_millis(time.unix_millis())
        .ok_or_else(|| fleet_runtime_ports::workspace_decode_error::corrupt("clock"))?;
    let applied = apply_checked_receipt(
        tx,
        machine,
        enrollment,
        &message_id,
        payload,
        applying_time,
        ids,
    )
    .await?;
    Ok(DirectWriteOutcome {
        outcome: AppliedReceiptItem {
            message_id,
            outcome: applied.outcome.outcome,
            settled_wake: applied.outcome.settled_wake,
            held_wake_refusal: applied.outcome.held_wake_refusal,
            held_wake_not_known: applied.outcome.held_wake_not_known,
        },
        alarm: applied.alarm,
    })
}
