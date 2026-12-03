#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Mac schedule start claims and their ordered replay evidence.

use chrono::{SecondsFormat, TimeDelta};
use sqlite_storage_maintenance::TransactionStart;
use sqlx::SqliteConnection;
use workspace_model::{
    Timestamp,
    s4b_schedule_wire::{ScheduleRunId, ScheduleRunOutcome, StartAttempt},
};

use crate::{MachineLocalStore, MachineLocalStoreError};

pub const SCHEDULE_ATTEMPT_RETENTION: TimeDelta = TimeDelta::days(60);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleAttemptClaim {
    Execute,
    Replay(Vec<ScheduleRunOutcome>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleOutcomeWrite {
    Recorded,
    Duplicate,
    StaleAttempt,
}

#[derive(Debug, thiserror::Error)]
pub enum ScheduleAttemptStoreError {
    #[error("schedule attempt storage unavailable")]
    Storage(#[from] sqlx::Error),
    #[error("invalid stored schedule attempt")]
    Corrupt,
    #[error("schedule outcome is out of order")]
    InvalidOutcome,
}

pub struct ScheduleAttemptStore(MachineLocalStore);

impl ScheduleAttemptStore {
    pub async fn open(path: &std::path::Path) -> Result<Self, MachineLocalStoreError> {
        MachineLocalStore::open(path).await.map(Self)
    }

    pub async fn close(self) -> Result<(), MachineLocalStoreError> {
        self.0.close().await
    }

    /// Looks up replay without reserving work or updating the store.
    pub async fn replay(
        &mut self,
        run_id: &ScheduleRunId,
        attempt: StartAttempt,
    ) -> Result<Option<Vec<ScheduleRunOutcome>>, ScheduleAttemptStoreError> {
        Ok(read(&mut self.0.connection, run_id)
            .await?
            .and_then(|row| row.replay(attempt)))
    }

    pub async fn admit_and_claim(
        &mut self,
        run_id: &ScheduleRunId,
        attempt: StartAttempt,
        now: Timestamp,
    ) -> Result<ScheduleAttemptClaim, ScheduleAttemptStoreError> {
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let stored = read(&mut tx, run_id).await?;
        if let Some(outcomes) = stored.and_then(|row| row.replay(attempt)) {
            tx.commit().await?;
            return Ok(ScheduleAttemptClaim::Replay(outcomes));
        }
        let now = canonical_time(now);
        sqlx::query(
            "INSERT INTO schedule_run_attempts(run_id, attempt, outcomes_json, created_at, updated_at)
             VALUES (?1, ?2, '[]', ?3, ?3)
             ON CONFLICT(run_id) DO UPDATE SET attempt=excluded.attempt, outcomes_json='[]',
             updated_at=max(schedule_run_attempts.updated_at,excluded.updated_at)",
        ).bind(run_id.as_str()).bind(i64::from(attempt.get())).bind(now)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(ScheduleAttemptClaim::Execute)
    }

    pub async fn record_outcome(
        &mut self,
        run_id: &ScheduleRunId,
        attempt: StartAttempt,
        outcome: &ScheduleRunOutcome,
        now: Timestamp,
    ) -> Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError> {
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let Some(mut row) = read(&mut tx, run_id)
            .await?
            .filter(|row| row.attempt == attempt)
        else {
            tx.commit().await?;
            return Ok(ScheduleOutcomeWrite::StaleAttempt);
        };
        if row.outcomes.contains(outcome) {
            tx.commit().await?;
            return Ok(ScheduleOutcomeWrite::Duplicate);
        }
        row.outcomes.push(outcome.clone());
        if !ordered(&row.outcomes) {
            return Err(ScheduleAttemptStoreError::InvalidOutcome);
        }
        let encoded = serde_json::to_string(&row.outcomes)
            .map_err(|_| ScheduleAttemptStoreError::InvalidOutcome)?;
        sqlx::query("UPDATE schedule_run_attempts SET outcomes_json=?, updated_at=max(updated_at,?) WHERE run_id=?")
            .bind(encoded).bind(canonical_time(now)).bind(run_id.as_str()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(ScheduleOutcomeWrite::Recorded)
    }

    pub async fn prune(&mut self, now: Timestamp) -> Result<u64, ScheduleAttemptStoreError> {
        let Some(cutoff) = now.checked_sub_signed(SCHEDULE_ATTEMPT_RETENTION) else {
            return Ok(0);
        };
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let pruned = sqlx::query("DELETE FROM schedule_run_attempts WHERE updated_at <= ?")
            .bind(canonical_time(cutoff))
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(pruned)
    }
}

struct Attempt {
    attempt: StartAttempt,
    outcomes: Vec<ScheduleRunOutcome>,
}

impl Attempt {
    fn replay(self, attempt: StartAttempt) -> Option<Vec<ScheduleRunOutcome>> {
        match attempt.cmp(&self.attempt) {
            std::cmp::Ordering::Less => Some(Vec::new()),
            std::cmp::Ordering::Equal => Some(self.outcomes),
            std::cmp::Ordering::Greater
                if matches!(
                    self.outcomes.first(),
                    Some(ScheduleRunOutcome::TurnAccepted { .. })
                ) =>
            {
                Some(self.outcomes)
            }
            std::cmp::Ordering::Greater => None,
        }
    }
}

async fn read(
    connection: &mut SqliteConnection,
    id: &ScheduleRunId,
) -> Result<Option<Attempt>, ScheduleAttemptStoreError> {
    let stored = sqlx::query_as::<_, (String, i64, String, String, String)>(
        "SELECT run_id, attempt, outcomes_json, created_at, updated_at FROM schedule_run_attempts WHERE run_id=?",
    ).bind(id.as_str()).fetch_optional(connection).await?;
    stored
        .map(|(run_id, attempt, json, created_at, updated_at)| {
            let corrupt = ScheduleAttemptStoreError::Corrupt;
            let parsed =
                ScheduleRunId::try_from(run_id).map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
            if &parsed != id || checked_time(&created_at)? > checked_time(&updated_at)? {
                return Err(corrupt);
            }
            let attempt: StartAttempt = u8::try_from(attempt)
                .ok()
                .and_then(|value| value.try_into().ok())
                .ok_or(ScheduleAttemptStoreError::Corrupt)?;
            let outcomes: Vec<ScheduleRunOutcome> =
                serde_json::from_str(&json).map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
            if !ordered(&outcomes) {
                return Err(corrupt);
            }
            Ok(Attempt { attempt, outcomes })
        })
        .transpose()
}

fn ordered(outcomes: &[ScheduleRunOutcome]) -> bool {
    use ScheduleRunOutcome as Outcome;
    matches!(
        outcomes,
        [] | [Outcome::StartFailed { .. }]
            | [Outcome::TurnAccepted { .. }]
            | [
                Outcome::TurnAccepted { .. },
                Outcome::TurnFinished {} | Outcome::TurnFailed { .. }
            ]
    )
}

fn canonical_time(at: Timestamp) -> String {
    at.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn checked_time(raw: &str) -> Result<Timestamp, ScheduleAttemptStoreError> {
    let parsed = raw
        .parse()
        .map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
    if canonical_time(parsed) != raw {
        return Err(ScheduleAttemptStoreError::Corrupt);
    }
    Ok(parsed)
}

#[cfg(test)]
#[path = "schedule_attempt_store_test.rs"]
mod tests;
