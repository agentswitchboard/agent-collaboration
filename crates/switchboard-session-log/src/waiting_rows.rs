//! The stored rows of prompts waiting to run, and the one decoder every reader of them shares.
//! A row that cannot be read is told apart from a read that failed.

use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};
use switchboard_session_payloads::{WaitingReason, WaitingReasonKind};

use crate::{
    SessionLogCodec, SessionLogEventPayload, SessionLogKey, SessionLogStoreError,
    command_events::{CommandEvent, CommandReceipt, ReceiptAction, WaitingState},
    session_rows::{reported_row_id, stored_count, stored_flag},
    waiting_list::WaitingEntry,
};

pub(crate) const WAITING_ROWS: &str = "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, waiting.hold_reason, \
    events.event_number, events.format_version, events.encoding, events.event_kind, \
    events.request_id AS event_request_id, events.body, \
    COALESCE(length(CAST(events.body AS BLOB)), 0) AS stored_bytes \
    FROM session_waiting_prompts AS waiting \
    LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id";

// A replacement keeps the previous history's waiting rows. A missing referenced event
// is corruption, so keep its row: the capture leaves it out and reports it.
pub(crate) const CAPTURE_WAITING_SQL: &str = "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, waiting.hold_reason, \
            events.event_number, events.format_version, events.encoding, events.event_kind, \
            events.request_id AS event_request_id, events.body \
     FROM session_waiting_prompts AS waiting \
     LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id \
     WHERE waiting.session_log_id = ? AND (events.history_id = ? OR events.event_id IS NULL) \
     ORDER BY waiting.queue_order LIMIT ?";

/// Every waiting prompt with the session it belongs to, for the report a start makes.
const REPORTED_WAITING_SQL: &str = "SELECT waiting.waiting_row_id, headers.session_key, \
            waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, waiting.hold_reason, \
            events.event_number, events.format_version, events.encoding, events.event_kind, \
            events.request_id AS event_request_id, events.body \
     FROM session_waiting_prompts AS waiting \
     LEFT JOIN session_headers AS headers ON headers.session_log_id = waiting.session_log_id \
     LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id \
     ORDER BY waiting.waiting_row_id";

/// A damaged event may have referred to a much larger paste. Its stored
/// byte length is the fallback charge. A missing event still costs a slot
/// but has no stored bytes to charge.
pub(crate) fn stored_event_bytes(row: &SqliteRow) -> Result<usize, SessionLogStoreError> {
    usize::try_from(row.try_get::<i64, _>("stored_bytes")?)
        .map_err(|_| SessionLogStoreError::InvalidRow("stored_bytes"))
}

/// Why a waiting row gave no entry.
pub(crate) enum WaitingRowFault {
    /// This row, or the event it names, does not hold a waiting prompt. The others may.
    Damaged,
    /// The read itself failed, so it says nothing about any row.
    Read(SessionLogStoreError),
}

/// One column of a waiting row. Only a value of the wrong kind is that row's damage.
fn waiting_column<'row, Value>(row: &'row SqliteRow, name: &str) -> Result<Value, WaitingRowFault>
where
    Value: sqlx::Decode<'row, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    row.try_get(name).map_err(|error| match error {
        sqlx::Error::ColumnDecode { .. } => WaitingRowFault::Damaged,
        error => WaitingRowFault::Read(SessionLogStoreError::from_sqlx(error)),
    })
}

/// The one decoder of a waiting row, by column name: the row and the event it names must
/// agree on the request and its place.
pub(crate) fn waiting_entry(
    codec: &SessionLogCodec,
    row: &SqliteRow,
) -> Result<WaitingEntry, WaitingRowFault> {
    use WaitingRowFault::Damaged;
    let request_id: String = waiting_column(row, "request_id")?;
    if waiting_column::<&str>(row, "event_request_id")? != request_id {
        return Err(Damaged);
    }
    let record = codec
        .decode(
            waiting_column(row, "format_version")?,
            waiting_column(row, "encoding")?,
            waiting_column(row, "event_kind")?,
            request_id.clone(),
            waiting_column(row, "body")?,
        )
        .map_err(|_| Damaged)?;
    let SessionLogEventPayload::Command {
        command:
            CommandEvent::Queued {
                receipt:
                    CommandReceipt {
                        action: ReceiptAction::Prompt { prompt },
                        ..
                    },
                authority,
                queue_order,
                ..
            },
    } = record.payload
    else {
        return Err(Damaged);
    };
    let order = u32::try_from(waiting_column::<i64>(row, "queue_order")?).map_err(|_| Damaged)?;
    let version =
        u32::try_from(waiting_column::<i64>(row, "entry_version")?).map_err(|_| Damaged)?;
    if order == 0 || order != queue_order || version == 0 {
        return Err(Damaged);
    }
    let paused = stored_flag(waiting_column(row, "paused")?, "paused").map_err(|_| Damaged)?;
    let hold_reason = waiting_column::<Option<String>>(row, "hold_reason")?
        .map(|name| serde_json::from_value::<WaitingReason>(serde_json::Value::String(name)))
        .transpose()
        .map_err(|_| Damaged)?;
    if hold_reason.is_some_and(|reason| !paused || reason.kind() == WaitingReasonKind::Passing) {
        return Err(Damaged);
    }
    Ok(WaitingEntry {
        hold_reason,
        request_id: request_id.parse().map_err(|_| Damaged)?,
        order,
        version,
        state: if paused {
            WaitingState::Paused
        } else {
            WaitingState::Queued
        },
        prompt,
        authority,
        queued_event_number: stored_count(waiting_column(row, "event_number")?, "event_number")
            .map_err(|_| Damaged)?,
    })
}

/// A waiting prompt no reader can use: whose it is, when that is known, and its row.
pub(crate) struct DamagedWaitingRow {
    pub(crate) session: Option<SessionLogKey>,
    pub(crate) row_id: String,
}

/// Every waiting prompt this Router cannot read, so a start can name it. Nothing decides on
/// this: a restart pauses the queue without reading it (D35).
pub(crate) async fn damaged_waiting_rows(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
) -> Result<Vec<DamagedWaitingRow>, SessionLogStoreError> {
    let rows = sqlx::query(REPORTED_WAITING_SQL)
        .fetch_all(connection)
        .await?;
    let mut damaged = Vec::new();
    for row in &rows {
        match waiting_entry(codec, row) {
            Ok(_) => {}
            Err(WaitingRowFault::Damaged) => damaged.push(DamagedWaitingRow {
                session: row
                    .try_get::<Option<String>, _>("session_key")
                    .ok()
                    .flatten()
                    .map(SessionLogKey::new),
                row_id: reported_row_id(row, "waiting_row_id"),
            }),
            Err(WaitingRowFault::Read(error)) => return Err(error),
        }
    }
    Ok(damaged)
}
