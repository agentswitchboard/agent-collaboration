#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Schedule persistence on a borrowed organization transaction.

use central_engine_model::{EngineTime, StateTag};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type, query, query_as};
use workspace_ids::{AutomationId, CentralSessionId, MachineId, SessionId, SessionRef};

use crate::s4b_due_entries::{
    keep_due, projected_run_due, projected_schedule_due, s4b_run_due_key, s4b_schedule_due_key,
};
use crate::s4b_schedule_store_rows::{
    DispatchedRunAttachment, StoredRun, StoredRunEntry, StoredSchedule, StoredScheduleEntry,
    creator_key, json, stored_expiry, token,
};
use crate::{
    ScheduleActor, ScheduleCreator, ScheduleLifecycleState, ScheduleRecord, ScheduleRunId,
    ScheduleRunRecord,
};

#[derive(sqlx::FromRow)]
struct RunPresence {
    has_runs: i64,
}

#[derive(sqlx::FromRow)]
struct StoredReport {
    payload_json: String,
}

#[derive(sqlx::FromRow)]
pub(crate) struct StoredReceipt {
    pub caller_scope: String,
    pub operation_kind: String,
    pub request_fingerprint: String,
    pub reply_json: String,
}

#[derive(sqlx::FromRow)]
struct StoredLiveSessionRoute {
    central_session_id: String,
    current_machine_id: String,
    current_enrollment_id: String,
    current_agent_session_id: String,
    attachment_generation: i64,
    session_state: String,
    enrollment_state: Option<String>,
    enrollment_ended_at: Option<String>,
}

pub(crate) enum DispatchTarget {
    Attached(DispatchedRunAttachment),
    Closed,
    Unavailable,
}

pub(crate) struct ScheduleRepository<'tx, T> {
    pub tx: &'tx mut T,
}

pub(crate) struct Visibility {
    creator: Option<String>,
    target: Option<SessionRef>,
    central_session_id: Option<CentralSessionId>,
}

impl Visibility {
    pub(crate) fn for_actor(
        actor: &ScheduleActor,
        central_session_id: Option<CentralSessionId>,
    ) -> Result<Self, StoreFailure> {
        Ok(match actor {
            ScheduleActor::Owner { .. } => Self {
                creator: None,
                target: None,
                central_session_id: None,
            },
            ScheduleActor::Person { .. } => Self {
                creator: Some(creator_key(&actor.as_creator())?),
                target: None,
                central_session_id: None,
            },
            ScheduleActor::Session { session } => Self {
                creator: Some(creator_key(&actor.as_creator())?),
                target: Some(session.clone()),
                central_session_id,
            },
        })
    }
}

fn session_bindings(target: Option<&SessionRef>) -> (Option<String>, Option<String>) {
    target.map_or((None, None), |target| {
        (
            Some(target.machine_id.as_str().to_owned()),
            Some(target.session_id.as_str().to_owned()),
        )
    })
}

pub(crate) struct ScheduleListRead<'a> {
    pub visibility: Visibility,
    pub after: Option<&'a AutomationId>,
    pub state: Option<String>,
    pub target: Option<&'a SessionRef>,
    pub target_central_session_id: Option<CentralSessionId>,
    pub creator: Option<ScheduleCreator>,
    pub limit: i64,
}

pub(crate) struct RunListRead<'a> {
    pub visibility: Visibility,
    pub after: Option<&'a workspace_model::s4b_schedule_wire::ScheduleRunId>,
    pub schedule: Option<&'a AutomationId>,
    pub state: Option<String>,
    pub limit: i64,
}

impl<T: CentralTransaction> ScheduleRepository<'_, T>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    pub(crate) async fn live_session(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<CentralSessionId>, StoreFailure> {
        let Some(route) = query_as::<_, StoredLiveSessionRoute>(
            "SELECT s.central_session_id, s.current_machine_id, s.current_enrollment_id,
                    s.current_agent_session_id, s.attachment_generation,
                    s.session_state, e.state AS enrollment_state, e.ended_at AS enrollment_ended_at
             FROM actor_machine_sessions AS s
             LEFT JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
             WHERE s.current_machine_id = ?1 AND s.current_agent_session_id = ?2
               AND s.session_state = 'active'",
        )
        .bind(target.machine_id.as_str().to_owned())
        .bind(target.session_id.as_str().to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?
        else {
            return Ok(None);
        };
        if route.session_state != "active"
            || route.enrollment_state.as_deref() != Some("enrolled")
            || route.enrollment_ended_at.is_some()
        {
            return Ok(None);
        }
        route
            .central_session_id
            .parse()
            .map(Some)
            .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))
    }

    pub(crate) async fn resolve_live_session_attachment(
        &mut self,
        central_session_id: &CentralSessionId,
    ) -> Result<Option<DispatchedRunAttachment>, StoreFailure> {
        Ok(match self.dispatch_target(central_session_id).await? {
            DispatchTarget::Attached(live) => Some(live),
            DispatchTarget::Closed | DispatchTarget::Unavailable => None,
        })
    }

    pub(crate) async fn dispatch_target(
        &mut self,
        central_session_id: &CentralSessionId,
    ) -> Result<DispatchTarget, StoreFailure> {
        let Some(route) = query_as::<_, StoredLiveSessionRoute>(
            "SELECT s.central_session_id, s.current_machine_id, s.current_enrollment_id,
                    s.current_agent_session_id, s.attachment_generation,
                    s.session_state, e.state AS enrollment_state, e.ended_at AS enrollment_ended_at
             FROM actor_machine_sessions AS s
             LEFT JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
             WHERE s.central_session_id = ?1",
        )
        .bind(central_session_id.as_str().to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?
        else {
            return Ok(DispatchTarget::Unavailable);
        };
        if route.session_state == "closed" {
            return Ok(DispatchTarget::Closed);
        }
        if route.session_state != "active"
            || route.enrollment_state.as_deref() != Some("enrolled")
            || route.enrollment_ended_at.is_some()
        {
            return Ok(DispatchTarget::Unavailable);
        }
        if route.current_enrollment_id.is_empty() || route.attachment_generation < 1 {
            return Err(corrupt("actor_machine_sessions.attachment_generation"));
        }
        Ok(DispatchTarget::Attached(DispatchedRunAttachment {
            target: SessionRef {
                machine_id: MachineId::try_from(route.current_machine_id)
                    .map_err(|_| corrupt("actor_machine_sessions.current_machine_id"))?,
                session_id: SessionId::try_from(route.current_agent_session_id)
                    .map_err(|_| corrupt("actor_machine_sessions.current_agent_session_id"))?,
            },
            enrollment_id: Some(route.current_enrollment_id),
            attachment_generation: Some(route.attachment_generation),
        }))
    }

    pub(crate) async fn schedule_entry(
        &mut self,
        id: &AutomationId,
    ) -> Result<Option<StoredScheduleEntry>, StoreFailure> {
        query_as::<_, StoredSchedule>(
            "SELECT * FROM automation_schedules WHERE automation_id = ? AND schedule_kind = 's4b'",
        )
        .bind(id.as_str().to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?
        .map(StoredSchedule::decode)
        .transpose()
    }

    pub(crate) async fn schedule(
        &mut self,
        id: &AutomationId,
    ) -> Result<Option<ScheduleRecord>, StoreFailure> {
        Ok(self.schedule_entry(id).await?.map(|entry| entry.record))
    }

    pub(crate) async fn schedules_on_target(
        &mut self,
        target: &SessionRef,
        target_central_session_id: Option<&CentralSessionId>,
    ) -> Result<Vec<ScheduleRecord>, StoreFailure> {
        // The ownership rule needs at most one existing schedule, with the owner first.
        let rows = query_as::<_, StoredSchedule>(
            "SELECT * FROM automation_schedules WHERE schedule_kind = 's4b'
             AND ((?3 IS NOT NULL AND target_central_session_id = ?3)
                  OR (target_machine_id = ?1 AND target_session_id = ?2))
             ORDER BY ownership = 'ownThread' DESC, automation_id LIMIT 1",
        )
        .bind(target.machine_id.as_str().to_owned())
        .bind(target.session_id.as_str().to_owned())
        .bind(target_central_session_id.map(|id| id.as_str().to_owned()))
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?;
        rows.into_iter()
            .map(|row| row.decode().map(|entry| entry.record))
            .collect()
    }

    pub(crate) async fn list_schedules(
        &mut self,
        read: ScheduleListRead<'_>,
    ) -> Result<Vec<ScheduleRecord>, StoreFailure> {
        let (visible_machine, visible_session) = session_bindings(read.visibility.target.as_ref());
        let (target_machine, target_session) = session_bindings(read.target);
        let visible_central = read
            .visibility
            .central_session_id
            .as_ref()
            .map(|id| id.as_str().to_owned());
        let target_central = read
            .target_central_session_id
            .as_ref()
            .map(|id| id.as_str().to_owned());
        let rows = query_as::<_, StoredSchedule>(
            "SELECT * FROM automation_schedules WHERE schedule_kind = 's4b' AND automation_id > ?1
             AND (?2 IS NULL OR state = ?2)
             AND (?3 IS NULL OR (target_machine_id = ?3 AND target_session_id = ?4)
                  OR (?10 IS NOT NULL AND target_central_session_id = ?10))
             AND (?5 IS NULL OR created_by_key = ?5)
             AND (?6 IS NULL OR created_by_key = ?6
                  OR (target_machine_id = ?7 AND target_session_id = ?8)
                  OR (?9 IS NOT NULL AND target_central_session_id = ?9))
             ORDER BY automation_id LIMIT ?11",
        )
        .bind(read.after.map_or("", AutomationId::as_str).to_owned())
        .bind(read.state)
        .bind(target_machine)
        .bind(target_session)
        .bind(read.creator.as_ref().map(creator_key).transpose()?)
        .bind(read.visibility.creator)
        .bind(visible_machine)
        .bind(visible_session)
        .bind(visible_central)
        .bind(target_central)
        .bind(read.limit)
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?;
        rows.into_iter()
            .map(|row| row.decode().map(|entry| entry.record))
            .collect()
    }

    pub(crate) async fn run_entry(
        &mut self,
        id: &str,
    ) -> Result<Option<StoredRunEntry>, StoreFailure> {
        query_as::<_, StoredRun>(
            "SELECT r.*, s.target_machine_id AS owner_machine, s.target_session_id AS owner_session
             FROM automation_schedule_runs r LEFT JOIN automation_schedules s
               ON s.automation_id = r.schedule_id AND s.schedule_kind = 's4b'
             WHERE r.run_id = ?",
        )
        .bind(id.to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?
        .map(StoredRun::decode)
        .transpose()
    }

    pub(crate) async fn run(
        &mut self,
        id: &str,
    ) -> Result<Option<ScheduleRunRecord>, StoreFailure> {
        Ok(self.run_entry(id).await?.map(|entry| entry.record))
    }

    pub(crate) async fn list_runs(
        &mut self,
        read: RunListRead<'_>,
    ) -> Result<Vec<ScheduleRunRecord>, StoreFailure> {
        let (visible_machine, visible_session) = session_bindings(read.visibility.target.as_ref());
        let visible_central = read
            .visibility
            .central_session_id
            .as_ref()
            .map(|id| id.as_str().to_owned());
        let rows = query_as::<_, StoredRun>(
            "SELECT r.*, s.target_machine_id AS owner_machine, s.target_session_id AS owner_session
             FROM automation_schedule_runs r
             JOIN automation_schedules s ON s.automation_id = r.schedule_id
             WHERE s.schedule_kind = 's4b' AND r.run_id < ?1
             AND (?2 IS NULL OR r.schedule_id = ?2) AND (?3 IS NULL OR r.state = ?3)
             AND (?4 IS NULL OR s.created_by_key = ?4
                  OR (s.target_machine_id = ?5 AND s.target_session_id = ?6)
                  OR (?7 IS NOT NULL AND s.target_central_session_id = ?7))
             ORDER BY r.run_id DESC LIMIT ?8",
        )
        .bind(
            read.after
                .map_or(
                    "g",
                    workspace_model::s4b_schedule_wire::ScheduleRunId::as_str,
                )
                .to_owned(),
        )
        .bind(read.schedule.map(|key| key.as_str().to_owned()))
        .bind(read.state)
        .bind(read.visibility.creator)
        .bind(visible_machine)
        .bind(visible_session)
        .bind(visible_central)
        .bind(read.limit)
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?;
        rows.into_iter()
            .map(|row| row.decode().map(|entry| entry.record))
            .collect()
    }

    pub(crate) async fn latest_non_missed_run(
        &mut self,
        id: &AutomationId,
    ) -> Result<Option<ScheduleRunRecord>, StoreFailure> {
        // Intervening overlap misses never hide an earlier non-missed run whose lifetime
        // spanned a later mark, regardless of whether its timeout settled first.
        query_as::<_, StoredRun>(
            "SELECT r.*, s.target_machine_id AS owner_machine, s.target_session_id AS owner_session
             FROM automation_schedule_runs r JOIN automation_schedules s ON s.automation_id = r.schedule_id
             WHERE r.schedule_id = ? AND r.state <> 'missed'
             ORDER BY r.run_id DESC LIMIT 1",
        )
        .bind(id.as_str().to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?
        .map(|row| row.decode().map(|entry| entry.record))
        .transpose()
    }

    pub(crate) async fn unended_runs(
        &mut self,
        id: &AutomationId,
    ) -> Result<Vec<StoredRunEntry>, StoreFailure> {
        // Decode predecessor rows before using them to suppress a firing.
        query_as::<_, StoredRun>(
            "SELECT r.*, s.target_machine_id AS owner_machine, s.target_session_id AS owner_session
             FROM automation_schedule_runs r JOIN automation_schedules s ON s.automation_id = r.schedule_id
             WHERE r.schedule_id = ? AND r.state NOT IN ('finished','timed_out','failed','missed','start_unconfirmed')",
        )
        .bind(id.as_str().to_owned())
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?
        .into_iter().map(StoredRun::decode).collect()
    }

    pub(crate) async fn schedule_due(
        &mut self,
        schedule: &ScheduleRecord,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        let has_runs = if schedule.state == ScheduleLifecycleState::Finished {
            query_as::<_, RunPresence>(
                "SELECT EXISTS(SELECT 1 FROM automation_schedule_runs WHERE schedule_id = ?) AS has_runs",
            ).bind(schedule.schedule_id.as_str().to_owned())
                .fetch_one(self.tx.executor()).await.map_err(read_failure)?.has_runs != 0
        } else {
            false
        };
        Ok(projected_schedule_due(schedule, has_runs))
    }

    pub(crate) async fn remove_expired_schedule(
        &mut self,
        schedule: &ScheduleRecord,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        require_one::<T>(query("DELETE FROM automation_schedules WHERE automation_id = ? AND schedule_kind = 's4b'")
            .bind(schedule.schedule_id.as_str().to_owned()).execute(self.tx.executor()).await)?;
        keep_due(
            self.tx,
            s4b_schedule_due_key(schedule.schedule_id.as_str()),
            Some(projected_schedule_due(schedule, false)),
            None,
            now,
        )
        .await
    }

    pub(crate) async fn remove_expired_run(
        &mut self,
        run: &ScheduleRunRecord,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        query("DELETE FROM automation_events WHERE automation_kind = 's4b_schedule_run' AND automation_id = ?")
            .bind(run.run_id.as_str().to_owned()).execute(self.tx.executor()).await.map_err(read_failure)?;
        require_one::<T>(
            query("DELETE FROM automation_schedule_runs WHERE run_id = ?")
                .bind(run.run_id.as_str().to_owned())
                .execute(self.tx.executor())
                .await,
        )?;
        keep_due(
            self.tx,
            s4b_run_due_key(run.run_id.as_str()),
            Some(projected_run_due(run)?),
            None,
            now,
        )
        .await?;
        let Some(schedule) = self.schedule(&run.schedule_id).await? else {
            return Err(corrupt("automation_schedule_runs.schedule_id"));
        };
        if schedule.state == ScheduleLifecycleState::Finished
            && let Some(due) = self.schedule_due(&schedule).await?
        {
            if crate::is_schedule_retention_eligible(&schedule, now) {
                return self.remove_expired_schedule(&schedule, now).await;
            }
            keep_due(
                self.tx,
                s4b_schedule_due_key(schedule.schedule_id.as_str()),
                None,
                Some(due),
                now,
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) async fn save_schedule(
        &mut self,
        prior: Option<&ScheduleRecord>,
        next: &ScheduleRecord,
        target_central_session_id: Option<&CentralSessionId>,
    ) -> Result<(), StoreFailure> {
        next.check().map_err(|_| corrupt("automation_schedules"))?;
        let state = token(&next.state, "state")?;
        let next_due = next.next_due_at.map(format_utc_millis);
        let evaluated = next.evaluated_through_at.map(format_utc_millis);
        let updated = format_utc_millis(next.updated_at);
        let result = if let Some(prior) = prior {
            query(
                "UPDATE automation_schedules SET text = ?1, run_timeout_seconds = ?2, state = ?3,
                 next_due_at = ?4, evaluated_through_at = ?5, updated_at = ?6
                 WHERE automation_id = ?7 AND schedule_kind = 's4b' AND updated_at = ?8
                 AND text = ?9 AND run_timeout_seconds = ?10 AND state = ?11
                 AND next_due_at IS ?12 AND evaluated_through_at IS ?13",
            )
            .bind(next.instruction.as_str().to_owned())
            .bind(i64::from(next.run_timeout.seconds()))
            .bind(state)
            .bind(next_due)
            .bind(evaluated)
            .bind(updated)
            .bind(next.schedule_id.as_str().to_owned())
            .bind(format_utc_millis(prior.updated_at))
            .bind(prior.instruction.as_str().to_owned())
            .bind(i64::from(prior.run_timeout.seconds()))
            .bind(token(&prior.state, "state")?)
            .bind(prior.next_due_at.map(format_utc_millis))
            .bind(prior.evaluated_through_at.map(format_utc_millis))
            .execute(self.tx.executor())
            .await
        } else {
            query(
                "INSERT INTO automation_schedules(
                 automation_id, target, timing_rule, anchor_at, expires_at, evaluated_through_at,
                 text, next_due_at, state, created_at, updated_at, schedule_kind, target_machine_id,
                 target_session_id, target_central_session_id, ownership, run_timeout_seconds,
                 created_by_json, created_by_key, ends_at_json)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 's4b', ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(next.schedule_id.as_str().to_owned())
            .bind(json(&next.target, "target")?)
            .bind(json(&next.timing, "timing_rule")?)
            .bind(format_utc_millis(next.anchor_at))
            .bind(stored_expiry(next.ends_at, next.anchor_at))
            .bind(evaluated)
            .bind(next.instruction.as_str().to_owned())
            .bind(next_due)
            .bind(state)
            .bind(format_utc_millis(next.created_at))
            .bind(updated)
            .bind(next.target.machine_id.as_str().to_owned())
            .bind(next.target.session_id.as_str().to_owned())
            .bind(target_central_session_id.map(|id| id.as_str().to_owned()))
            .bind(token(&next.ownership, "ownership")?)
            .bind(i64::from(next.run_timeout.seconds()))
            .bind(json(&next.creator, "created_by_json")?)
            .bind(creator_key(&next.creator)?)
            .bind(json(&next.ends_at, "ends_at_json")?)
            .execute(self.tx.executor())
            .await
        };
        require_one::<T>(result)?;
        let prior_due = match prior {
            Some(prior) => Some(self.schedule_due(prior).await?),
            None => None,
        };
        let next_due = self.schedule_due(next).await?;
        keep_due(
            self.tx,
            s4b_schedule_due_key(next.schedule_id.as_str()),
            prior_due,
            next_due,
            next.updated_at,
        )
        .await
    }

    pub(crate) async fn save_run(
        &mut self,
        prior: Option<&ScheduleRunRecord>,
        next: &ScheduleRunRecord,
        target_central_session_id: Option<&CentralSessionId>,
        dispatched_attachment: Option<&DispatchedRunAttachment>,
    ) -> Result<(), StoreFailure> {
        next.check()
            .map_err(|_| corrupt("automation_schedule_runs"))?;
        let state = next.state_tag().to_owned();
        let detail = json(&next.state, "state_json")?;
        let retries = i64::from(next.retry_count.get());
        let updated = format_utc_millis(next.updated_at);
        let (dispatched_machine, dispatched_session) =
            session_bindings(dispatched_attachment.map(|d| &d.target));
        let dispatched_enrollment = dispatched_attachment.and_then(|d| d.enrollment_id.clone());
        let dispatched_generation = dispatched_attachment.and_then(|d| d.attachment_generation);
        let result = if let Some(prior) = prior {
            query(
                "UPDATE automation_schedule_runs
                 SET retry_count = ?, state = ?, state_json = ?,
                     dispatched_machine_id = ?, dispatched_agent_session_id = ?,
                     dispatched_enrollment_id = ?, dispatched_attachment_generation = ?,
                     updated_at = ?
                 WHERE run_id = ? AND state_json = ? AND updated_at = ?",
            )
            .bind(retries)
            .bind(state)
            .bind(detail)
            .bind(dispatched_machine)
            .bind(dispatched_session)
            .bind(dispatched_enrollment)
            .bind(dispatched_generation)
            .bind(updated)
            .bind(next.run_id.as_str().to_owned())
            .bind(json(&prior.state, "state_json")?)
            .bind(format_utc_millis(prior.updated_at))
            .execute(self.tx.executor())
            .await
        } else {
            query(
                "INSERT INTO automation_schedule_runs(
                 run_id, schedule_id, instruction_text, target_machine_id, target_session_id,
                 target_central_session_id, dispatched_machine_id, dispatched_agent_session_id,
                 dispatched_enrollment_id, dispatched_attachment_generation,
                 effective_timeout_seconds, due_at, retry_count, state, state_json, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(next.run_id.as_str().to_owned()).bind(next.schedule_id.as_str().to_owned())
            .bind(next.instruction_text.as_str().to_owned()).bind(next.target.machine_id.as_str().to_owned())
            .bind(next.target.session_id.as_str().to_owned())
            .bind(target_central_session_id.map(|id| id.as_str().to_owned()))
            .bind(dispatched_machine).bind(dispatched_session)
            .bind(dispatched_enrollment).bind(dispatched_generation)
            .bind(i64::from(next.effective_timeout.seconds()))
            .bind(format_utc_millis(next.due_at)).bind(retries).bind(state).bind(detail)
            .bind(format_utc_millis(next.created_at)).bind(updated)
            .execute(self.tx.executor()).await
        };
        require_one::<T>(result)?;
        keep_due(
            self.tx,
            s4b_run_due_key(next.run_id.as_str()),
            prior.map(projected_run_due).transpose()?,
            projected_run_due(next)?,
            next.updated_at,
        )
        .await
    }

    pub(crate) async fn receipt(
        &mut self,
        operation: &str,
    ) -> Result<Option<StoredReceipt>, StoreFailure> {
        query_as(
            "SELECT caller_scope, operation_kind, request_fingerprint, reply_json
             FROM automation_operation_receipts WHERE operation_id = ?",
        )
        .bind(operation.to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)
    }

    pub(crate) async fn save_receipt(
        &mut self,
        operation: &str,
        receipt: StoredReceipt,
        at: central_engine_model::EngineTime,
    ) -> Result<(), StoreFailure> {
        require_one::<T>(query(
            "INSERT INTO automation_operation_receipts(operation_id, caller_scope, operation_kind,
             request_fingerprint, reply_json, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6)",
        )
        .bind(operation.to_owned()).bind(receipt.caller_scope).bind(receipt.operation_kind)
        .bind(receipt.request_fingerprint).bind(receipt.reply_json).bind(format_utc_millis(at))
        .execute(self.tx.executor()).await)
    }

    pub(crate) async fn recorded_report(
        &mut self,
        run: &ScheduleRunId,
        report_key: &str,
    ) -> Result<Option<String>, StoreFailure> {
        query_as::<_, StoredReport>(
            "SELECT payload_json FROM automation_events
             WHERE automation_kind = 's4b_schedule_run' AND automation_id = ? AND event_kind = ? LIMIT 1",
        )
        .bind(run.as_str().to_owned()).bind(report_key.to_owned())
        .fetch_optional(self.tx.executor()).await.map_err(read_failure)
        .map(|row| row.map(|row| row.payload_json))
    }

    pub(crate) async fn save_report(
        &mut self,
        run: &ScheduleRunId,
        report_key: String,
        payload: String,
        at: central_engine_model::EngineTime,
        event_id: String,
    ) -> Result<(), StoreFailure> {
        require_one::<T>(query(
            "INSERT INTO automation_events(event_id, automation_kind, automation_id, event_kind, payload_json, created_at, updated_at)
             VALUES (?1, 's4b_schedule_run', ?2, ?3, ?4, ?5, ?5)",
        )
        .bind(event_id).bind(run.as_str().to_owned()).bind(report_key).bind(payload).bind(format_utc_millis(at))
        .execute(self.tx.executor()).await)
    }
}

pub(crate) fn require_one<T: CentralTransaction>(
    result: Result<<T::Database as Database>::QueryResult, sqlx::Error>,
) -> Result<(), StoreFailure> {
    let result = result.map_err(|_| StoreFailure::Unavailable)?;
    if T::rows_affected(result) == 1 {
        Ok(())
    } else {
        Err(StoreFailure::Unavailable)
    }
}

pub(crate) fn read_failure(error: sqlx::Error) -> StoreFailure {
    if let sqlx::Error::ColumnDecode { index, .. } = error {
        corrupt(&index)
    } else {
        StoreFailure::Unavailable
    }
}
