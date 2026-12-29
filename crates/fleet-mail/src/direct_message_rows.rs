//! Validate persisted receipt evidence as one direct lifecycle.
use crate::direct_message::{DirectLifecycle, FinalReceipt, active_due_mark};
use central_storage::StoreFailure;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use workspace_ids::{MachineId, MessageId, RequestId};
use workspace_model::{Timestamp, central_mail as mail};

pub(crate) struct DirectMessageRow {
    pub id: MessageId,
    pub sender: workspace_model::ActorIdentityId,
    pub sender_request_id: RequestId,
    pub recipient: MachineId,
    pub cutoff: Timestamp,
    pub still_waiting_mark: Option<Timestamp>,
    pub deadline_mark: Timestamp,
    /// The one mark this row is next due at, as `cancel_due_at` stores it.
    pub active_mark: Timestamp,
    pub lifecycle: DirectLifecycle,
    pub still_waiting_notified_at: Option<Timestamp>,
    pub deadline_settled_at: Option<Timestamp>,
}

#[derive(Eq, PartialEq, sqlx::FromRow)]
pub(crate) struct StoredDirectState {
    #[sqlx(rename = "message_id!: String")]
    pub(crate) message_id: String,
    pub(crate) sender: String,
    pub(crate) message_kind: String,
    pub(crate) state: String,
    pub(crate) failure_reason: Option<String>,
    pub(crate) cancel_due_at: Option<String>,
    pub(crate) sender_request_id: Option<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
    pub(crate) target_machine_id: String,
    pub(crate) delivery_window_ends_at: Option<String>,
    pub(crate) delivered_arrived_at: Option<String>,
    pub(crate) seen_completed_at: Option<String>,
    pub(crate) deadline_settled_at: Option<String>,
    pub(crate) still_waiting_due_at: Option<String>,
    pub(crate) still_waiting_notified_at: Option<String>,
}

fn parse<T: std::str::FromStr>(value: &str, field: &str) -> Result<T, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}
fn required<T: std::str::FromStr>(value: Option<&str>, field: &str) -> Result<T, StoreFailure> {
    parse(value.ok_or_else(|| corrupt(field))?, field)
}
fn enum_value<T: serde::de::DeserializeOwned>(value: &str, field: &str) -> Result<T, StoreFailure> {
    serde_json::from_value(serde_json::Value::String(value.to_owned())).map_err(|_| corrupt(field))
}

/// The stored timing columns of one direct message, before any is trusted.
#[derive(Clone, Copy)]
pub(super) struct StoredDirectDeadline<'row> {
    pub(super) delivery_window_ends_at: Option<&'row str>,
    pub(super) cancel_due_at: Option<&'row str>,
    pub(super) still_waiting_due_at: Option<&'row str>,
    pub(super) still_waiting_notified_at: Option<&'row str>,
    pub(super) deadline_settled_at: Option<&'row str>,
}

pub(super) struct DirectDeadlineEvidence {
    pub(super) cutoff: Timestamp,
    pub(super) still_waiting_mark: Option<Timestamp>,
    pub(super) deadline_mark: Timestamp,
    pub(super) active_mark: Timestamp,
    pub(super) still_waiting_notified_at: Option<Timestamp>,
    pub(super) settled_at: Option<Timestamp>,
}

/// A stored engine time must be supported and spelled exactly as Central writes it.
fn canonical_time(stored: &str, column: &str) -> Result<Timestamp, StoreFailure> {
    let time: Timestamp = parse(stored, column)?;
    if !central_engine_model::supported_time(time) || format_utc_millis(time) != stored {
        return Err(corrupt(column));
    }
    Ok(time)
}

pub(super) fn decode_direct_deadline(
    created_at: Timestamp,
    stored: StoredDirectDeadline<'_>,
) -> Result<DirectDeadlineEvidence, StoreFailure> {
    let cutoff_column = "mail_messages.delivery_window_ends_at";
    let mark_column = "mail_messages.cancel_due_at";
    let still_waiting_column = "mail_messages.still_waiting_due_at";
    let notified_column = "mail_messages.still_waiting_notified_at";
    let settled_column = "mail_messages.deadline_settled_at";

    let cutoff: Timestamp = required(stored.delivery_window_ends_at, cutoff_column)?;
    if cutoff < created_at
        || stored.delivery_window_ends_at != Some(format_utc_millis(cutoff).as_str())
    {
        return Err(corrupt(cutoff_column));
    }
    let deadline_mark = crate::message_deadline::direct_deadline_occurrence(cutoff)
        .ok_or_else(|| corrupt(mark_column))?;
    let still_waiting_mark = stored
        .still_waiting_due_at
        .map(|text| canonical_time(text, still_waiting_column))
        .transpose()?;
    if still_waiting_mark.is_some_and(|mark| {
        mark >= deadline_mark || !crate::message_deadline::is_due_grid_mark(mark)
    }) {
        return Err(corrupt(still_waiting_column));
    }
    let still_waiting_notified_at = stored
        .still_waiting_notified_at
        .map(|text| canonical_time(text, notified_column))
        .transpose()?;
    if still_waiting_notified_at
        .is_some_and(|notified_at| still_waiting_mark.is_none_or(|mark| notified_at < mark))
    {
        return Err(corrupt(notified_column));
    }
    let active_mark = active_due_mark(still_waiting_mark, still_waiting_notified_at, deadline_mark);
    if stored.cancel_due_at != Some(format_utc_millis(active_mark).as_str()) {
        return Err(corrupt(mark_column));
    }
    let settled_at = stored
        .deadline_settled_at
        .map(|text| canonical_time(text, settled_column))
        .transpose()?;
    if settled_at.is_some_and(|settled_at| {
        // The deadline settles only once no still-waiting notice is owed.
        settled_at < deadline_mark || active_mark != deadline_mark
    }) {
        return Err(corrupt(settled_column));
    }
    Ok(DirectDeadlineEvidence {
        cutoff,
        still_waiting_mark,
        deadline_mark,
        active_mark,
        still_waiting_notified_at,
        settled_at,
    })
}

impl StoredDirectState {
    pub(crate) fn decode_direct_message(&self) -> Result<DirectMessageRow, StoreFailure> {
        if self.message_kind != "direct" {
            return Err(corrupt("mail_messages.message_kind"));
        }
        let mail::MessageSender::Actor(sender) =
            serde_json::from_str(&self.sender).map_err(|_| corrupt("mail_messages.sender"))?
        else {
            return Err(corrupt("mail_messages.sender"));
        };
        let created_at: Timestamp = parse(&self.created_at, "mail_messages.created_at")?;
        let _: Timestamp = parse(&self.updated_at, "mail_messages.updated_at")?;
        let deadline = decode_direct_deadline(
            created_at,
            StoredDirectDeadline {
                delivery_window_ends_at: self.delivery_window_ends_at.as_deref(),
                cancel_due_at: self.cancel_due_at.as_deref(),
                still_waiting_due_at: self.still_waiting_due_at.as_deref(),
                still_waiting_notified_at: self.still_waiting_notified_at.as_deref(),
                deadline_settled_at: self.deadline_settled_at.as_deref(),
            },
        )?;
        Ok(DirectMessageRow {
            id: parse(&self.message_id, "mail_messages.message_id")?,
            sender,
            sender_request_id: required(
                self.sender_request_id.as_deref(),
                "mail_messages.sender_request_id",
            )?,
            recipient: parse(&self.target_machine_id, "mail_messages.target_machine_id")?,
            cutoff: deadline.cutoff,
            still_waiting_mark: deadline.still_waiting_mark,
            deadline_mark: deadline.deadline_mark,
            active_mark: deadline.active_mark,
            lifecycle: self.decode_lifecycle()?,
            still_waiting_notified_at: deadline.still_waiting_notified_at,
            deadline_settled_at: deadline.settled_at,
        })
    }

    fn decode_lifecycle(&self) -> Result<DirectLifecycle, StoreFailure> {
        let arrived = self
            .delivered_arrived_at
            .as_deref()
            .map(|text| parse(text, "mail_messages.delivered_arrived_at"))
            .transpose()?;
        let seen = self
            .seen_completed_at
            .as_deref()
            .map(|text| parse(text, "mail_messages.seen_completed_at"))
            .transpose()?;
        let refused = self
            .failure_reason
            .as_deref()
            .map(|text| enum_value(text, "mail_messages.failure_reason"))
            .transpose()?;
        match (self.state.as_str(), arrived, seen, refused) {
            ("queued", None, None, None) => Ok(DirectLifecycle::Queued),
            ("delivered", Some(arrived_at), None, None) => {
                Ok(DirectLifecycle::Delivered { arrived_at })
            }
            ("seen", arrived_at, Some(completed_at), None) => Ok(DirectLifecycle::Final {
                receipt: FinalReceipt::Seen { completed_at },
                arrived_at,
            }),
            ("refused", arrived_at, None, Some(reason)) => Ok(DirectLifecycle::Final {
                receipt: FinalReceipt::Refused { reason },
                arrived_at,
            }),
            _ => Err(corrupt("mail_messages.state")),
        }
    }
}

pub(crate) fn enum_text(value: impl serde::Serialize) -> Result<String, StoreFailure> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => Ok(text),
        _ => Err(corrupt("mail_messages.receipt")),
    }
}

#[cfg(test)]
#[path = "direct_message_rows_test.rs"]
mod tests;
