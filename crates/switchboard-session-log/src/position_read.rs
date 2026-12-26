//! Read the queue and head through the same connection and snapshot.
use super::{CAPTURE_WAITING_SQL, WaitingRowFault, damaged_request_id};
use crate::{
    CapturedPosition, ItemCut, MAX_WAITING_ENTRIES, SessionLogCodec, SessionLogKey,
    SessionLogStore, SessionLogStoreError,
};

pub(crate) async fn capture_position_on(
    connection: &mut sqlx::SqliteConnection,
    codec: &SessionLogCodec,
    session_key: &SessionLogKey,
) -> Result<Option<CapturedPosition>, SessionLogStoreError> {
    let Some(head) = crate::session_log_store::read_head(connection, session_key).await? else {
        return Ok(None);
    };
    let query = CAPTURE_WAITING_SQL;
    #[cfg(test)]
    let query = if crate::schema::upgrade::before_hold_reasons(connection).await {
        crate::schema::upgrade::RELEASE_CAPTURE
    } else {
        query
    };
    let rows = sqlx::query(query)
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
    let mut previous_was_uncertain = false;
    for row in &rows {
        match SessionLogStore::waiting_entry(codec, row) {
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
                unreadable_request_ids.push(damaged_request_id(row)?);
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
