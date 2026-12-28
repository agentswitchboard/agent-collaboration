//! Read the queue and head through the same connection and snapshot.
use crate::{
    CapturedPosition, ItemCut, MAX_WAITING_ENTRIES, SessionLogCodec, SessionLogKey,
    SessionLogStoreError,
    session_rows::reported_row_id,
    waiting_rows::{CAPTURE_WAITING_SQL, WaitingRowFault, waiting_entry},
};
use sqlx::Row;

pub(crate) async fn capture_position_on(
    connection: &mut sqlx::SqliteConnection,
    codec: &SessionLogCodec,
    session_key: &SessionLogKey,
) -> Result<Option<CapturedPosition>, SessionLogStoreError> {
    let Some(head) = crate::session_log_store::read_head(connection, session_key).await? else {
        return Ok(None);
    };
    let mut rows = sqlx::query(CAPTURE_WAITING_SQL)
        .bind(&head.session_log_id)
        .bind(head.history_id.as_str())
        .bind(
            i64::try_from(MAX_WAITING_ENTRIES + 1)
                .map_err(|_| SessionLogStoreError::InvalidRow("waiting limit"))?,
        )
        .fetch_all(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let mut unreadable_request_ids = Vec::new();
    if rows.len() > MAX_WAITING_ENTRIES {
        // A previous release could reuse slots after losing a claim. Keep pins
        // bounded and let each removal bring the next entry into the window.
        rows = sqlx::query(
            "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version,
                    waiting.paused, waiting.hold_reason, events.event_number,
                    events.format_version, events.encoding, events.event_kind,
                    events.request_id AS event_request_id, events.body
             FROM session_waiting_prompts AS waiting
             LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id
             WHERE waiting.session_log_id = ? AND (events.history_id = ? OR events.event_id IS NULL)
             ORDER BY waiting.queue_order, events.event_number",
        )
        .bind(&head.session_log_id)
        .bind(head.history_id.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        if !rows
            .iter()
            .any(|row| row.try_get::<&str, _>("hold_reason").ok() == Some("mayHaveBeenSent"))
        {
            return Err(SessionLogStoreError::InvalidRow("waiting count"));
        }
        for row in rows.drain(MAX_WAITING_ENTRIES..) {
            unreadable_request_ids.push(reported_row_id(&row, "request_id"));
        }
    }
    // SQLite seeks by queue order. Only ties need the original admission number.
    rows.sort_by_key(|row| {
        (
            row.try_get::<i64, _>("queue_order").ok(),
            row.try_get::<i64, _>("event_number").ok(),
        )
    });
    let mut waiting = Vec::with_capacity(rows.len());
    let mut previous = 0;
    let mut previous_was_uncertain = false;
    for row in &rows {
        match waiting_entry(codec, row) {
            Ok(entry)
                // Older Routers could reuse a place once a claim removed its row.
                // Only a recovered, non-runnable claim may precede such a tie.
                if (entry.order > previous || (entry.order == previous && previous_was_uncertain))
                    && (1..=head.newest_event_number).contains(&entry.queued_event_number) =>
            {
                previous = entry.order;
                previous_was_uncertain = entry.hold_reason == Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent);
                waiting.push(entry);
            }
            Ok(_) | Err(WaitingRowFault::Damaged) => {
                unreadable_request_ids.push(reported_row_id(row, "request_id"));
            }
            Err(WaitingRowFault::Read(error)) => return Err(error),
        }
    }
    Ok(Some(CapturedPosition {
        history_id: head.history_id,
        cut: ItemCut {
            event_number: head.newest_event_number,
            last_item_place: head.last_item_place,
        },
        waiting,
        unreadable_request_ids,
    }))
}
