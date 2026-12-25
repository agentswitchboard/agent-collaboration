//! The epoch-grid deadline for a recipient's stored or requested cadence.
use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::{NoticeCadence, Timestamp};

pub(crate) fn notice_due_with_cadence(
    decision_at: Timestamp,
    cadence: NoticeCadence,
) -> Result<Timestamp, StoreFailure> {
    central_engine_model::aligned_strictly_after(decision_at, cadence.seconds())
        .ok_or_else(|| corrupt("mail_notification_windows.due_at"))
}

#[cfg(test)]
#[path = "recipient_cadence_test.rs"]
mod tests;
