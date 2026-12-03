//! The expiry of one wake offer whose 24-hour window has ended, planned for a transaction the
//! composer already holds. The wake delivery that waits on the offer is settled in that same
//! transaction, so the offer and its delivery never disagree, even when Central's own expiry of
//! the message has not run yet.
use crate::message_deadline::EXPIRED_24_HOURS;
use central_engine_model::InstanceKey;
use central_storage::{GuardedStatement, RowExpectation, SqlValue, Statement, StoreFailure};
use fleet_engine::{
    DueItemKey, DueKind, DueTableChange, plan_due_item_attempt_clear, plan_due_table_change,
};
use fleet_runtime_ports::stored_values::format_utc_millis;
use workspace_ids::MessageId;
use workspace_model::Timestamp;

macro_rules! wake_offer_expiry {
    ($emit:ident, $message:expr, $now:expr) => {
        $emit!(
            "src/queries/expire_wake_offer.sql",
            EXPIRED_24_HOURS.to_owned(),
            format_utc_millis($now),
            $message.to_string(),
            format_utc_millis($now)
        )
    };
}

/// Cancels the queued wake offer `message_id` as expired at `now`, when its window has ended,
/// and retires its expiry entry with that entry's attempt history, so an expiry that failed
/// before is not left reported as failing once the offer is settled. Exactly that one offer
/// must change, or nothing commits.
pub fn plan_wake_offer_expiry(
    message_id: &MessageId,
    now: Timestamp,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    macro_rules! guarded_update {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            GuardedStatement {
                statement: Statement {
                    sql: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)),
                    args: vec![$(SqlValue::Text($arg)),+],
                },
                expect: RowExpectation::Exactly(1),
            }
        };
    }
    let expiry_entry = DueItemKey {
        kind: DueKind::SystemMessageExpiry,
        subject: InstanceKey(message_id.to_string()),
    };
    let mut statements = vec![
        wake_offer_expiry!(guarded_update, message_id, now),
        plan_due_item_attempt_clear(&expiry_entry),
    ];
    statements.extend(plan_due_table_change(
        &DueTableChange::RemoveItem(expiry_entry),
        now,
    )?);
    Ok(statements)
}

#[cfg(test)]
#[path = "wake_offer_expiry_test.rs"]
mod tests;
