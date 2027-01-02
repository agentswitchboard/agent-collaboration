//! SQLite reads and guarded writes for an idle chain.
use super::{SessionRef, StoreError, WarmProgress, WarmReservation, WarmStop};
use crate::{ProviderOperationStore, provider_operation_store::OneStatementWrite};
struct StoredProgress {
    last_real_turn_ended_at_ms: Option<i64>,
    warm_last_turn_ended_at_ms: Option<i64>,
    warm_pings_sent: Option<i64>,
    warm_stopped_reason: Option<String>,
}

impl StoredProgress {
    fn decode(&self) -> Result<Option<WarmProgress>, StoreError> {
        let stop = self
            .warm_stopped_reason
            .as_deref()
            .map(WarmStop::decode)
            .transpose()?;
        let Some(real) = self.last_real_turn_ended_at_ms else {
            return Ok(None);
        };
        let (end, count) = match (self.warm_last_turn_ended_at_ms, self.warm_pings_sent) {
            (None, None) if stop.is_none() => (real, 0),
            (Some(end), Some(count)) => (
                end,
                u32::try_from(count).map_err(|_| StoreError::InvalidRecord)?,
            ),
            _ => return Err(StoreError::InvalidRecord),
        };
        if real < 0 || end < 0 {
            return Err(StoreError::InvalidRecord);
        }
        Ok(Some(WarmProgress {
            last_real_end_ms: real,
            last_turn_end_ms: end,
            pings_sent: count,
            stopped: stop,
        }))
    }
}

fn session_key(target: &SessionRef) -> (String, String, String) {
    (
        target.endpoint.service_id.clone().into(),
        target.endpoint.endpoint_id.clone().into(),
        target.session_id.clone().into(),
    )
}

impl ProviderOperationStore {
    async fn stored_progress(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<StoredProgress>, StoreError> {
        let (service, endpoint, session) = session_key(target);
        Ok(sqlx::query_file_as!(
            StoredProgress,
            "src/queries/read_warm_progress.sql",
            service,
            endpoint,
            session
        )
        .fetch_optional(self.connection_mut().await?)
        .await?)
    }

    pub async fn warm_progress(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<WarmProgress>, StoreError> {
        self.stored_progress(target)
            .await?
            .map(|row| row.decode())
            .transpose()
            .map(Option::flatten)
    }

    /// Compare the entire observed anchor in the write, so a racing reset cannot spend its budget.
    pub async fn reserve_warm_ping(
        &mut self,
        target: &SessionRef,
        input: &str,
        submitted_at_ms: i64,
        expected_count: u32,
    ) -> Result<WarmReservation, StoreError> {
        if submitted_at_ms < 0 || input.is_empty() || input.contains('\0') {
            return Err(StoreError::InvalidRecord);
        }
        let row = self
            .stored_progress(target)
            .await?
            .ok_or(StoreError::NotFound)?;
        row.decode()?;
        let count = i64::from(expected_count);
        let reserved_count = i64::from(
            expected_count
                .checked_add(1)
                .ok_or(StoreError::InvalidRecord)?,
        );
        let (service, endpoint, session) = session_key(target);
        let result = sqlx::query_file!(
            "src/queries/reserve_warm_ping.sql",
            service,
            endpoint,
            session,
            input,
            submitted_at_ms,
            row.last_real_turn_ended_at_ms,
            count,
            row.warm_last_turn_ended_at_ms
        )
        .execute_as_transaction(self)
        .await?;
        if result.rows_affected() != 1 {
            return Err(StoreError::TransitionConflict);
        }
        Ok(WarmReservation {
            target: target.clone(),
            input: input.to_owned(),
            anchor: row.last_real_turn_ended_at_ms,
            previous_end: row.warm_last_turn_ended_at_ms,
            previous_count: row.warm_pings_sent,
            previous_stop: row.warm_stopped_reason,
            reserved_count,
        })
    }

    pub async fn refund_warm_ping(
        &mut self,
        reservation: WarmReservation,
    ) -> Result<bool, StoreError> {
        let (service, endpoint, session) = session_key(&reservation.target);
        let result = sqlx::query_file!(
            "src/queries/refund_warm_ping.sql",
            service,
            endpoint,
            session,
            reservation.previous_end,
            reservation.previous_count,
            reservation.previous_stop,
            reservation.input,
            reservation.anchor,
            reservation.reserved_count
        )
        .execute_as_transaction(self)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn finish_warm_ping(
        &mut self,
        target: &SessionRef,
        input: &str,
        progress: WarmProgress,
    ) -> Result<bool, StoreError> {
        if progress.last_turn_end_ms < 0
            || progress.last_real_end_ms < 0
            || progress.pings_sent == 0
        {
            return Err(StoreError::InvalidRecord);
        }
        let (service, endpoint, session) = session_key(target);
        let count = i64::from(progress.pings_sent);
        let stopped = progress.stopped.map(WarmStop::code);
        let result = sqlx::query_file!(
            "src/queries/finish_warm_ping.sql",
            service,
            endpoint,
            session,
            progress.last_turn_end_ms,
            stopped,
            progress.last_real_end_ms,
            count,
            input
        )
        .execute_as_transaction(self)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}
