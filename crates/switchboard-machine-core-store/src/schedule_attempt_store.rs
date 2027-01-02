#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Mac schedule start claims and their ordered replay evidence.

use chrono::{SecondsFormat, TimeDelta};
use sqlite_storage_maintenance::TransactionStart;
use sqlx::{Row as _, SqliteConnection};
use workspace_model::{
    Timestamp,
    s4b_schedule_wire::{ScheduleRunId, ScheduleRunOutcome, StartAttempt},
};

use crate::{MachineLocalStore, MachineLocalStoreError};

pub const SCHEDULE_ATTEMPT_RETENTION: TimeDelta = TimeDelta::days(60);

const ACCEPTED_WITHOUT_TERMINAL: &str =
    "SELECT run_id, attempt, outcomes_json, acknowledged_count, pending_delivery,
            created_at, updated_at, session_id, endpoint_id, turn_id, deadline_at_ms
     FROM schedule_run_attempts WHERE recovery_pending = 1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendingScheduleCursor {
    pub row_id: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingSchedulePage {
    pub items: Vec<PendingScheduleAttempt>,
    pub next_cursor: Option<PendingScheduleCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingScheduleAttempt {
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
    pub acknowledged_count: usize,
    pub outcomes: Vec<ScheduleRunOutcome>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleAttemptClaim {
    Execute,
    Replay(Vec<ScheduleRunOutcome>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleOutcomeWrite {
    Recorded { count: usize },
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedTurnContext {
    pub session_id: String,
    pub endpoint_id: String,
    pub turn_id: Option<String>,
    pub deadline_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedAttemptRow {
    pub run_session_id: Option<workspace_ids::SessionId>,
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
    pub accepted_at: Timestamp,
    pub acknowledged: bool,
    pub session_id: Option<String>,
    pub endpoint_id: Option<String>,
    pub turn_id: Option<String>,
    pub deadline_at_ms: Option<i64>,
}

pub struct ScheduleAttemptStore(MachineLocalStore);

impl ScheduleAttemptStore {
    pub async fn open(path: &std::path::Path) -> Result<Self, MachineLocalStoreError> {
        MachineLocalStore::open(path).await.map(Self)
    }

    pub async fn close(self) -> Result<(), MachineLocalStoreError> {
        self.0.close().await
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
            "INSERT INTO schedule_run_attempts(run_id, attempt, outcomes_json, acknowledged_count, pending_delivery, recovery_pending, created_at, updated_at)
             VALUES (?1, ?2, '[]', 0, 0, 0, ?3, ?3)
             ON CONFLICT(run_id) DO UPDATE SET attempt=excluded.attempt, outcomes_json='[]',
             acknowledged_count=0, pending_delivery=0, recovery_pending=0,
             session_id=NULL, endpoint_id=NULL, turn_id=NULL, deadline_at_ms=NULL,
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
        self.record_with_context(run_id, attempt, outcome, now, None)
            .await
    }

    pub async fn accepted_without_terminal(
        &mut self,
    ) -> Result<Vec<AcceptedAttemptRow>, ScheduleAttemptStoreError> {
        let rows = sqlx::query(ACCEPTED_WITHOUT_TERMINAL)
            .fetch_all(self.0.connection_mut().await?)
            .await?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                let accepted = accepted_attempt(row);
                if accepted.is_none() {
                    tracing::warn!(
                        table = "schedule_run_attempts",
                        row_id = "unreadable",
                        reason = "invalid_recovery"
                    );
                }
                accepted
            })
            .collect())
    }

    pub async fn record_with_context(
        &mut self,
        run_id: &ScheduleRunId,
        attempt: StartAttempt,
        outcome: &ScheduleRunOutcome,
        now: Timestamp,
        context: Option<&AcceptedTurnContext>,
    ) -> Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError> {
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let Some(mut row) = read(&mut tx, run_id)
            .await?
            .filter(|row| row.attempt == attempt)
        else {
            tx.commit().await?;
            return Ok(ScheduleOutcomeWrite::StaleAttempt);
        };
        if matches!(outcome, ScheduleRunOutcome::TurnAccepted { .. })
            && let Some(context) = context
        {
            sqlx::query("UPDATE schedule_run_attempts SET session_id=?, endpoint_id=?, turn_id=coalesce(?,turn_id), deadline_at_ms=? WHERE run_id=?")
                .bind(&context.session_id).bind(&context.endpoint_id).bind(&context.turn_id).bind(context.deadline_at_ms).bind(run_id.as_str()).execute(&mut *tx).await?;
        }
        if row.outcomes.contains(outcome) {
            tx.commit().await?;
            return Ok(ScheduleOutcomeWrite::Duplicate);
        }
        row.outcomes.push(outcome.clone());
        if !ordered(&row.outcomes) {
            return Err(ScheduleAttemptStoreError::InvalidOutcome);
        }
        let count = row.outcomes.len();
        let recovery_pending = i64::from(matches!(
            row.outcomes.as_slice(),
            [ScheduleRunOutcome::TurnAccepted { .. }]
        ));
        let encoded = serde_json::to_string(&row.outcomes)
            .map_err(|_| ScheduleAttemptStoreError::InvalidOutcome)?;
        sqlx::query(
            "UPDATE schedule_run_attempts
             SET outcomes_json=?, pending_delivery=1, recovery_pending=?, updated_at=max(updated_at,?)
             WHERE run_id=?",
        )
        .bind(encoded)
        .bind(recovery_pending)
        .bind(canonical_time(now))
        .bind(run_id.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(ScheduleOutcomeWrite::Recorded { count })
    }

    pub async fn mark_acknowledged(
        &mut self,
        run_id: &ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> Result<(), ScheduleAttemptStoreError> {
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let Some(row) = read(&mut tx, run_id)
            .await?
            .filter(|row| row.attempt == attempt)
        else {
            tx.commit().await?;
            return Ok(());
        };
        let next = count.min(row.outcomes.len()).max(row.acknowledged_count);
        let pending = i64::from(next < row.outcomes.len());
        let next_i64 = i64::try_from(next).map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
        sqlx::query(
            "UPDATE schedule_run_attempts
             SET acknowledged_count=?, pending_delivery=?, updated_at=max(updated_at,?)
             WHERE run_id=?",
        )
        .bind(next_i64)
        .bind(pending)
        .bind(canonical_time(now))
        .bind(run_id.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn pending_for(
        &mut self,
        run_id: &ScheduleRunId,
        attempt: StartAttempt,
    ) -> Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError> {
        let Some(row) = read(self.0.connection_mut().await?, run_id)
            .await?
            .filter(|row| row.attempt == attempt)
        else {
            return Ok(None);
        };
        let Some(remaining) = row.outcomes.get(row.acknowledged_count..) else {
            return Ok(None);
        };
        if remaining.is_empty() {
            return Ok(None);
        }
        Ok(Some(PendingScheduleAttempt {
            run_id: run_id.clone(),
            attempt: row.attempt,
            acknowledged_count: row.acknowledged_count,
            outcomes: remaining.to_vec(),
        }))
    }

    pub async fn unacknowledged(
        &mut self,
        limit: usize,
        after: Option<&PendingScheduleCursor>,
    ) -> Result<PendingSchedulePage, ScheduleAttemptStoreError> {
        if limit == 0 {
            return Ok(PendingSchedulePage {
                items: Vec::new(),
                next_cursor: after.cloned(),
            });
        }
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        // Separate initial vs continuation query so SQLite seeks directly on `rowid > ?`
        // inside the partial index without rescanning earlier pending entries.
        let rows = match after {
            None => {
                sqlx::query(
                    "SELECT rowid AS cursor_row_id, run_id, attempt, outcomes_json, acknowledged_count, pending_delivery, created_at, updated_at
                     FROM schedule_run_attempts
                     WHERE pending_delivery = 1
                     ORDER BY rowid ASC
                     LIMIT ?1",
                )
                .bind(limit_i64)
                .fetch_all(self.0.connection_mut().await?)
                .await?
            }
            Some(cursor) => {
                sqlx::query(
                    "SELECT rowid AS cursor_row_id, run_id, attempt, outcomes_json, acknowledged_count, pending_delivery, created_at, updated_at
                     FROM schedule_run_attempts
                     WHERE pending_delivery = 1 AND rowid > ?1
                     ORDER BY rowid ASC
                     LIMIT ?2",
                )
                .bind(cursor.row_id)
                .bind(limit_i64)
                .fetch_all(self.0.connection_mut().await?)
                .await?
            }
        };
        let full_page = rows.len() == limit;
        let last_cursor = rows.last().and_then(|row| {
            Some(PendingScheduleCursor {
                row_id: row.try_get::<i64, _>("cursor_row_id").ok()?,
            })
        });
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(raw) = extract_row(&row) else {
                continue;
            };
            let Ok((run_id, attempt_row)) = decode_row(raw) else {
                // Isolate damaged pending rows so healthy restart reports continue draining.
                continue;
            };
            if let Some(remaining) = attempt_row.outcomes.get(attempt_row.acknowledged_count..)
                && !remaining.is_empty()
            {
                items.push(PendingScheduleAttempt {
                    run_id,
                    attempt: attempt_row.attempt,
                    acknowledged_count: attempt_row.acknowledged_count,
                    outcomes: remaining.to_vec(),
                });
            }
        }
        Ok(PendingSchedulePage {
            items,
            next_cursor: full_page.then_some(last_cursor).flatten(),
        })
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

fn accepted_attempt(row: &sqlx::sqlite::SqliteRow) -> Option<AcceptedAttemptRow> {
    let (run_id, stored) = decode_row(extract_row(row)?).ok()?;
    let [
        ScheduleRunOutcome::TurnAccepted {
            accepted_at,
            run_session_id,
        },
    ] = stored.outcomes.as_slice()
    else {
        return None;
    };
    Some(AcceptedAttemptRow {
        run_id,
        attempt: stored.attempt,
        run_session_id: run_session_id.clone(),
        accepted_at: *accepted_at,
        acknowledged: stored.acknowledged_count == 1,
        session_id: row.try_get("session_id").ok()?,
        endpoint_id: row.try_get("endpoint_id").ok()?,
        turn_id: row.try_get("turn_id").ok()?,
        deadline_at_ms: row.try_get("deadline_at_ms").ok()?,
    })
}

type StoredAttemptRow = (String, i64, String, i64, i64, String, String);

struct Attempt {
    attempt: StartAttempt,
    outcomes: Vec<ScheduleRunOutcome>,
    acknowledged_count: usize,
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
    let stored = sqlx::query_as::<_, StoredAttemptRow>(
        "SELECT run_id, attempt, outcomes_json, acknowledged_count, pending_delivery, created_at, updated_at
         FROM schedule_run_attempts WHERE run_id=?",
    )
    .bind(id.as_str())
    .fetch_optional(connection)
    .await?;
    stored
        .map(|raw| {
            let (parsed, attempt) = decode_row(raw)?;
            if &parsed != id {
                return Err(ScheduleAttemptStoreError::Corrupt);
            }
            Ok(attempt)
        })
        .transpose()
}

fn extract_row(row: &sqlx::sqlite::SqliteRow) -> Option<StoredAttemptRow> {
    Some((
        row.try_get("run_id").ok()?,
        row.try_get("attempt").ok()?,
        row.try_get("outcomes_json").ok()?,
        row.try_get("acknowledged_count").ok()?,
        row.try_get("pending_delivery").ok()?,
        row.try_get("created_at").ok()?,
        row.try_get("updated_at").ok()?,
    ))
}

fn decode_row(
    raw: StoredAttemptRow,
) -> Result<(ScheduleRunId, Attempt), ScheduleAttemptStoreError> {
    let (run_id, attempt, json, ack_count, pending, created_at, updated_at) = raw;
    let parsed = ScheduleRunId::try_from(run_id).map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
    if checked_time(&created_at)? > checked_time(&updated_at)? {
        return Err(ScheduleAttemptStoreError::Corrupt);
    }
    let attempt: StartAttempt = u8::try_from(attempt)
        .ok()
        .and_then(|value| value.try_into().ok())
        .ok_or(ScheduleAttemptStoreError::Corrupt)?;
    let outcomes: Vec<ScheduleRunOutcome> =
        serde_json::from_str(&json).map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
    if !ordered(&outcomes) {
        return Err(ScheduleAttemptStoreError::Corrupt);
    }
    let acknowledged_count =
        usize::try_from(ack_count).map_err(|_| ScheduleAttemptStoreError::Corrupt)?;
    if acknowledged_count > outcomes.len()
        || !matches!(pending, 0 | 1)
        || (pending == 1) != (acknowledged_count < outcomes.len())
    {
        return Err(ScheduleAttemptStoreError::Corrupt);
    }
    Ok((
        parsed,
        Attempt {
            attempt,
            outcomes,
            acknowledged_count,
        },
    ))
}

fn ordered(outcomes: &[ScheduleRunOutcome]) -> bool {
    use ScheduleRunOutcome as Outcome;
    matches!(
        outcomes,
        [] | [Outcome::StartFailed { .. }]
            | [Outcome::TurnAccepted { .. }]
            | [
                Outcome::TurnAccepted { .. },
                Outcome::TurnFinished { .. } | Outcome::TurnFailed { .. }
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

#[cfg(test)]
#[path = "schedule_recovery_upgrade_test.rs"]
mod recovery_upgrade;
