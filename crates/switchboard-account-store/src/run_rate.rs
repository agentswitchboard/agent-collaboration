use crate::AccountStore;
use Error::Unavailable;
use std::sync::atomic::Ordering;
use switchboard_account_contracts::{
    AccountProfileId, AccountProfileStorePort, AdapterPortError as Error, ObservationId,
    QuotaRunRateObservation as Observation, RunRateSpan,
};

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;
// Weekly quota is the longest known window. Keep one extra day across resets.
const WEEK_MS: i64 = 7 * DAY_MS;
// Give the writer back after 500 deletions to keep each write short.
const PRUNE_BATCH: u32 = 500;

impl AccountStore {
    pub(crate) async fn prune_after_insert(&self, now: i64, minutes: u32) {
        self.longest_window_ms
            .fetch_max(i64::from(minutes) * MINUTE_MS, Ordering::Relaxed);
        let day = now / DAY_MS;
        if self.last_prune_day.fetch_max(day, Ordering::Relaxed) >= day {
            return;
        }
        let cutoff = now - self.longest_window_ms.load(Ordering::Relaxed).max(WEEK_MS) - DAY_MS;
        if cutoff <= 0 {
            return;
        }
        loop {
            match self.prune_run_rate_observations(cutoff, PRUNE_BATCH).await {
                Ok(n) if n == u64::from(PRUNE_BATCH) => tokio::task::yield_now().await,
                Ok(_) => return,
                Err(_) => {
                    tracing::warn!(
                        "Quota history pruning failed. Will retry after a measurement on a later UTC day."
                    );
                    return;
                }
            }
        }
    }
}

pub(crate) fn validate_observation(
    obs: Observation,
    created_at: i64,
    updated_at: i64,
) -> Result<Observation, Error> {
    if obs.remaining_bps > 10_000
        || obs.window_minutes == 0
        || obs.observed_at_ms < 0
        || obs.reset_at_ms <= obs.observed_at_ms
        || created_at < obs.observed_at_ms
        || updated_at < created_at
    {
        return Err(Unavailable);
    }
    Ok(obs)
}

struct ObservationRow {
    id: String,
    window_minutes: i64,
    reset_at_ms: i64,
    remaining_bps: i64,
    observed_at_ms: i64,
    created_at: i64,
    updated_at: i64,
}

impl ObservationRow {
    fn decode(self) -> Result<Observation, Error> {
        ObservationId::try_from(self.id).map_err(|_| Unavailable)?;
        validate_observation(
            Observation {
                observed_at_ms: self.observed_at_ms,
                window_minutes: self.window_minutes.try_into().map_err(|_| Unavailable)?,
                reset_at_ms: self.reset_at_ms,
                remaining_bps: self.remaining_bps.try_into().map_err(|_| Unavailable)?,
            },
            self.created_at,
            self.updated_at,
        )
    }
}

impl AccountStore {
    pub(crate) async fn read_span(
        &self,
        id: AccountProfileId,
        window_minutes: u32,
        reset: i64,
        now: i64,
    ) -> Result<Option<RunRateSpan>, Error> {
        let profile = String::from(id);
        let minutes = i64::from(window_minutes);
        let start = reset.saturating_sub(minutes * MINUTE_MS).max(0);
        let mut tx = self.readers.begin().await.map_err(|_| Unavailable)?;
        let last = sqlx::query_file_as!(
            ObservationRow,
            "src/run_rate/last.sql",
            profile,
            minutes,
            reset,
            start,
            now
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| Unavailable)?;
        let Some(last) = last else {
            tx.commit().await.map_err(|_| Unavailable)?;
            return Ok(None);
        };
        let last = last.decode()?;
        let first = sqlx::query_file_as!(
            ObservationRow,
            "src/run_rate/first.sql",
            profile,
            minutes,
            reset,
            start,
            now
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Unavailable)?
        .decode()?;
        // Decode the witness too. A damaged row must never confer confidence.
        let has_middle = first.observed_at_ms < last.observed_at_ms
            && sqlx::query_file_as!(
                ObservationRow,
                "src/run_rate/middle.sql",
                profile,
                minutes,
                reset,
                first.observed_at_ms,
                last.observed_at_ms
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| Unavailable)?
            .map(ObservationRow::decode)
            .transpose()?
            .is_some();
        tx.commit().await.map_err(|_| Unavailable)?;
        Ok(Some(RunRateSpan {
            first,
            last,
            has_middle,
        }))
    }
}
