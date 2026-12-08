//! A session's header and history rows, written inside the caller's transaction, and the
//! decoding of stored counters. Shared by the store's reads and by every save.

use sqlx::SqliteConnection;

use crate::{SessionLogIdMint, SessionLogKey, SessionLogStoreError};

/// A session as the log first meets it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogSessionInput {
    pub session_key: SessionLogKey,
    pub agent_kind: Option<String>,
    pub agent_session_id: Option<String>,
}

/// Inserts a session's header and first history inside the caller's transaction, unless the
/// session already has a log.
pub(crate) async fn ensure_session_in(
    connection: &mut SqliteConnection,
    ids: &SessionLogIdMint,
    input: &SessionLogSessionInput,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM session_headers WHERE session_key = ?")
            .bind(input.session_key.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
    if existing.is_some() {
        return Ok(());
    }
    let session_log_id = ids.mint_text(at_ms);
    let history_id = ids.mint_text(at_ms);
    sqlx::query(
        "INSERT INTO session_headers (session_log_id, session_key, agent_kind, agent_session_id, \
         current_history_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&session_log_id)
    .bind(input.session_key.as_str())
    .bind(&input.agent_kind)
    .bind(&input.agent_session_id)
    .bind(&history_id)
    .bind(at_ms)
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    insert_history(connection, &history_id, &session_log_id, false, at_ms).await
}

/// Inserts an empty history for a session inside the caller's transaction.
pub(crate) async fn insert_history(
    connection: &mut SqliteConnection,
    history_id: &str,
    session_log_id: &str,
    start_may_be_missing: bool,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    sqlx::query(
        "INSERT INTO session_histories (history_id, session_log_id, newest_event_number, \
         next_item_place, start_may_be_missing, replaced, created_at, updated_at) \
         VALUES (?, ?, 0, 1, ?, 0, ?, ?)",
    )
    .bind(history_id)
    .bind(session_log_id)
    .bind(i64::from(start_may_be_missing))
    .bind(at_ms)
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(())
}

/// A stored counter as a number; a negative one marks the row invalid.
pub(crate) fn stored_count(value: i64, column: &'static str) -> Result<u64, SessionLogStoreError> {
    u64::try_from(value).map_err(|_| SessionLogStoreError::InvalidRow(column))
}

/// A stored boolean, which is exactly `0` or `1`; any other value marks the row invalid and
/// is never read as `false`.
pub(crate) fn stored_flag(value: i64, column: &'static str) -> Result<bool, SessionLogStoreError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(SessionLogStoreError::InvalidRow(column)),
    }
}
