//! SQLite session history responsibilities.
use super::{
    AccountId, ActiveSessionEvent, ActiveSessionEventKind, AsyncSqliteStateStore, ReservationId,
    Row, SqliteRow, StateStoreError, i64_to_u64, sqlx_error, u64_to_i64,
};

// Seek successive accounts in the route index, including removed accounts, then
// use its time range and probe only the reservations whose terminals will be deleted.
const COMPACT_COMPLETED_EVENTS: &str = "
DELETE FROM active_session_events WHERE id IN (
    WITH RECURSIVE route_accounts(account_id) AS (
        SELECT MIN(account_id) FROM active_session_events INDEXED BY active_session_events_route_lookup
         WHERE route_band = ?1
        UNION ALL
        SELECT (SELECT MIN(account_id)
                  FROM active_session_events INDEXED BY active_session_events_route_lookup
                 WHERE route_band = ?1 AND account_id > route_accounts.account_id)
          FROM route_accounts WHERE account_id IS NOT NULL
    ), completed AS MATERIALIZED (
        SELECT id, process_run_id, reservation_id, event_unix_seconds
          FROM active_session_events INDEXED BY active_session_events_route_lookup
         WHERE route_band = ?1
           AND account_id IN (SELECT account_id FROM route_accounts WHERE account_id IS NOT NULL)
           AND event_unix_seconds < ?2
           AND event_kind IN ('released', 'retired', 'stale_purged')
    )
    SELECT id FROM completed
    UNION ALL
    SELECT acquired.id
      FROM completed
     CROSS JOIN active_session_events acquired INDEXED BY active_session_events_reservation_terminal_lookup
     WHERE acquired.route_band = ?1
       AND acquired.process_run_id = completed.process_run_id
       AND acquired.reservation_id = completed.reservation_id
       AND acquired.event_kind = 'acquired'
       AND acquired.event_unix_seconds <= completed.event_unix_seconds
)";

impl AsyncSqliteStateStore {
    /// Loads active-session events for one route band.
    pub async fn active_session_events_for_route_band(
        &self,
        route_band: &str,
    ) -> Result<Vec<ActiveSessionEvent>, StateStoreError> {
        let rows = sqlx::query(
            "SELECT account_id, route_band, process_run_id, logical_session_id, reservation_id,
                    event_kind, event_unix_seconds, session_started_unix_seconds,
                    session_ended_unix_seconds, transport_kind
               FROM active_session_events
              WHERE route_band = ?1
              ORDER BY event_unix_seconds, id",
        )
        .bind(route_band)
        .fetch_all(&self.pool)
        .await
        .map_err(sqlx_error)?;

        rows.into_iter().map(parse_active_session_event).collect()
    }

    /// Returns the newest recorded activity event for one account and route band.
    pub async fn latest_active_session_activity_unix_seconds(
        &self,
        account_id: &AccountId,
        route_band: &str,
    ) -> Result<Option<u64>, StateStoreError> {
        let event_unix_seconds = sqlx::query_scalar!(
            "SELECT MAX(event_unix_seconds) AS \"event_unix_seconds?\"
               FROM active_session_events
              WHERE account_id = ?1 AND route_band = ?2",
            account_id.as_str(),
            route_band
        )
        .fetch_one(&self.pool)
        .await
        .map_err(sqlx_error)?;
        event_unix_seconds
            .map(|value| i64_to_u64(value, account_id.as_str(), "last_activity_unix_seconds"))
            .transpose()
    }

    /// Compacts completed active-session events whose terminal event predates the cutoff.
    ///
    /// An acquired event is retained until its matching released, retired, or stale-purged
    /// event is also eligible. This keeps a long-lived or not-yet-reconciled session available
    /// to interval reconstruction.
    pub async fn compact_completed_active_session_events_before(
        &self,
        route_band: &str,
        completed_before_unix_seconds: u64,
    ) -> Result<(), StateStoreError> {
        sqlx::query(COMPACT_COMPLETED_EVENTS)
            .bind(route_band)
            .bind(u64_to_i64(completed_before_unix_seconds)?)
            .execute(&self.pool)
            .await
            .map_err(sqlx_error)?;

        Ok(())
    }
}

fn parse_active_session_event(row: SqliteRow) -> Result<ActiveSessionEvent, StateStoreError> {
    let account_id_value = row.get::<String, _>(0);
    let account_id =
        AccountId::new(account_id_value.clone()).map_err(|_| StateStoreError::CorruptAccount {
            account_id: account_id_value.clone(),
            field: "account_id",
        })?;
    let event_kind_value = row.get::<String, _>(5);
    let event_kind = ActiveSessionEventKind::parse(&event_kind_value)?;

    Ok(ActiveSessionEvent::new(
        account_id,
        row.get::<String, _>(1),
        row.get::<String, _>(2),
        ReservationId::new(row.get::<String, _>(4)),
        event_kind,
        i64_to_u64(
            row.get::<i64, _>(6),
            &account_id_value,
            "event_unix_seconds",
        )?,
    )
    .with_logical_session_id(row.get::<String, _>(3))
    .with_session_interval(
        i64_to_u64(
            row.get::<i64, _>(7),
            &account_id_value,
            "session_started_unix_seconds",
        )?,
        row.get::<Option<i64>, _>(8)
            .map(|value| i64_to_u64(value, &account_id_value, "session_ended_unix_seconds"))
            .transpose()?,
        row.get::<String, _>(9),
    ))
}

#[cfg(test)]
#[path = "session_history_test.rs"]
mod tests;
