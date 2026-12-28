//! A direct send keeps a seven-day delivery window, clamped at Central admission (messages R10).
//! Fifteen minutes after sending, its sender is owed one notice that it still waits.
//! Both are due on the first grid mark at or after their own time.
use chrono::{DateTime, Duration, Utc};

/// The one delivery window, from when the agent sent the message.
pub(crate) const DELIVERY_WINDOW: Duration = Duration::days(7);
/// How long after sending the sender is told once that the message still waits.
pub(crate) const STILL_WAITING_NOTICE_AFTER: Duration = Duration::minutes(15);
/// Limits both delivery time for queued notices and the age of changes awaiting a notice.
pub const SYSTEM_MESSAGE_DELIVERY_WINDOW: Duration = Duration::hours(24);
pub(crate) const EXPIRED_24_HOURS: &str = "expired24Hours";
/// Due items run on this grid, like wakes.
const DUE_GRID_SECONDS: u32 = 5 * 60;

/// A notice or delivery outcome expires on the first grid mark at or after 24 hours.
pub(crate) fn system_message_deadline(created_at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let earliest = created_at.checked_add_signed(SYSTEM_MESSAGE_DELIVERY_WINDOW)?;
    central_engine_model::aligned_at_or_after(earliest, DUE_GRID_SECONDS)
}

/// Return the stored receipt mark for a direct send.
/// A sender clock ahead of Central cannot extend the delivery window. A send
/// already at its cutoff is admitted with zero time left. The mark is the first
/// grid point at or after cutoff.
pub fn direct_receipt_mark(
    sent_at: DateTime<Utc>,
    accepted_at: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    direct_deadline_occurrence(delivery_window_ends_at(sent_at, accepted_at)?)
}

/// Return the mark at which the sender is told a direct send still waits.
/// `None` means only the final outcome is owed: the deadline mark comes first,
/// or the send was admitted with no time left, so Central never offers it.
pub fn direct_still_waiting_mark(
    sent_at: DateTime<Utc>,
    accepted_at: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let notice_at =
        clamped_sent_at(sent_at, accepted_at)?.checked_add_signed(STILL_WAITING_NOTICE_AFTER)?;
    let cutoff = delivery_window_ends_at(sent_at, accepted_at)?;
    let deadline_mark = direct_deadline_occurrence(cutoff)?;
    central_engine_model::aligned_at_or_after(notice_at, DUE_GRID_SECONDS)
        .filter(|mark| cutoff > accepted_at && *mark < deadline_mark)
}

/// Whether a stored mark is one the due grid can fire.
pub(crate) fn is_due_grid_mark(mark: DateTime<Utc>) -> bool {
    central_engine_model::aligned_at_or_after(mark, DUE_GRID_SECONDS) == Some(mark)
}

pub(crate) fn direct_deadline_occurrence(cutoff: DateTime<Utc>) -> Option<DateTime<Utc>> {
    central_engine_model::aligned_at_or_after(cutoff, DUE_GRID_SECONDS)
}

pub(crate) fn delivery_window_ends_at(
    sent_at: DateTime<Utc>,
    accepted_at: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let cutoff = clamped_sent_at(sent_at, accepted_at)?.checked_add_signed(DELIVERY_WINDOW)?;
    // Central stores millisecond timestamps. Round up once so fractional
    // wire timestamps cannot bring the deadline forward or skip a mark.
    let round_up = i64::from(cutoff.timestamp_subsec_nanos() % 1_000_000 != 0);
    DateTime::from_timestamp_millis(cutoff.timestamp_millis().checked_add(round_up)?)
}

fn clamped_sent_at(sent_at: DateTime<Utc>, accepted_at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let earliest_send = accepted_at.checked_sub_signed(DELIVERY_WINDOW)?;
    Some(sent_at.clamp(earliest_send, accepted_at))
}

/// Whether the message's delivery window has run out at `now`: central never
/// pushes it after this, not even on reconnect.
#[cfg(test)]
#[must_use]
fn delivery_window_open(
    sent_at: DateTime<Utc>,
    accepted_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> bool {
    delivery_window_ends_at(sent_at, accepted_at).is_some_and(|cutoff| now < cutoff)
}

#[cfg(test)]
#[path = "message_deadline_test.rs"]
mod tests;
