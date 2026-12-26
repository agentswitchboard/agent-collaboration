//! The same stored rows and decoding on the writer and on read-only connections.
use super::{HEAD_SQL, SessionLogHead, StoredSessionLogEvent};
use crate::{
    SessionLogCodec, SessionLogEventId, SessionLogHistoryId, SessionLogKey, SessionLogStoreError,
    session_rows::{stored_count, stored_flag},
};
use sqlx::{Row, SqliteConnection};
use workspace_ids::{CentralSessionId, WorkspaceId};

pub(crate) async fn read_head(
    connection: &mut SqliteConnection,
    session_key: &SessionLogKey,
) -> Result<Option<SessionLogHead>, SessionLogStoreError> {
    let row = sqlx::query(HEAD_SQL)
        .bind(session_key.as_str())
        .fetch_optional(connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    row.map(|row| {
        Ok(SessionLogHead {
            session_log_id: row.get(0),
            history_id: SessionLogHistoryId::from_stored(row.get(1))?,
            newest_event_number: stored_count(row.get(2), "newest_event_number")?,
            last_item_place: stored_count(
                row.try_get("next_item_place")
                    .map_err(|_| SessionLogStoreError::InvalidRow("next_item_place"))?,
                "next_item_place",
            )?
            .checked_sub(1)
            .ok_or(SessionLogStoreError::InvalidRow("next_item_place"))?,
            workspace_id: row
                .get::<Option<String>, _>(3)
                .map(WorkspaceId::try_from)
                .transpose()
                .map_err(|_| SessionLogStoreError::InvalidRow("workspace_id"))?,
            central_session_id: row
                .get::<Option<String>, _>(4)
                .map(CentralSessionId::try_from)
                .transpose()
                .map_err(|_| SessionLogStoreError::InvalidRow("central_session_id"))?,
            start_may_be_missing: stored_flag(row.get(5), "start_may_be_missing")?,
        })
    })
    .transpose()
}

pub(crate) async fn read_events_after(
    connection: &mut SqliteConnection,
    codec: &SessionLogCodec,
    history_id: &SessionLogHistoryId,
    after_number: u64,
    limit: u32,
) -> Result<Vec<StoredSessionLogEvent>, SessionLogStoreError> {
    let rows = sqlx::query(
        "SELECT event_id, event_number, format_version, encoding, event_kind, request_id, body \
             FROM session_events WHERE history_id = ? AND event_number > ? \
             ORDER BY event_number LIMIT ?",
    )
    .bind(history_id.as_str())
    .bind(i64::try_from(after_number).unwrap_or(i64::MAX))
    .bind(i64::from(limit))
    .fetch_all(connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    rows.into_iter()
        .map(|row| {
            Ok(StoredSessionLogEvent {
                event_id: SessionLogEventId::from_stored(row.get(0))?,
                history_id: history_id.clone(),
                event_number: stored_count(row.get(1), "event_number")?,
                record: codec
                    .decode(row.get(2), row.get(3), row.get(4), row.get(5), row.get(6))
                    .map_err(SessionLogStoreError::Decode)?,
            })
        })
        .collect()
}
