//! Read the queue and head through the same connection and snapshot.
use crate::{
    CapturedPosition, ItemCut, MAX_WAITING_ENTRIES, SessionLogCodec, SessionLogKey,
    SessionLogStoreError,
    session_rows::reported_row_id,
    waiting_rows::{CAPTURE_WAITING_SQL, WaitingRowFault, waiting_entry},
};

pub(crate) async fn capture_position_on(
    connection: &mut sqlx::SqliteConnection,
    codec: &SessionLogCodec,
    session_key: &SessionLogKey,
) -> Result<Option<CapturedPosition>, SessionLogStoreError> {
    let Some(head) = crate::session_log_store::read_head(connection, session_key).await? else {
        return Ok(None);
    };
    let rows = sqlx::query(CAPTURE_WAITING_SQL)
        .bind(&head.session_log_id)
        .bind(head.history_id.as_str())
        .bind(
            i64::try_from(MAX_WAITING_ENTRIES + 1)
                .map_err(|_| SessionLogStoreError::InvalidRow("waiting limit"))?,
        )
        .fetch_all(connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    if rows.len() > MAX_WAITING_ENTRIES {
        return Err(SessionLogStoreError::InvalidRow("waiting count"));
    }
    let mut waiting = Vec::with_capacity(rows.len());
    let mut unreadable_request_ids = Vec::new();
    let mut previous = 0;
    for row in &rows {
        match waiting_entry(codec, row) {
            Ok(entry)
                if entry.order > previous
                    && (1..=head.newest_event_number).contains(&entry.queued_event_number) =>
            {
                previous = entry.order;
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
