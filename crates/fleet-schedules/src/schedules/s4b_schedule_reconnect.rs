//! A Welcome only records runs. The normal due driver owns every dispatch and retry.
use crate::s4b_schedule_repository::read_failure;
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type, query_as};

use crate::{MissedReason, ScheduleRunRecord, ScheduleRunState, ScheduleService};
use workspace_ids::MachineId;

#[derive(sqlx::FromRow)]
struct Candidate {
    automation_id: String,
}
#[derive(sqlx::FromRow)]
struct LastRun {
    run_id: String,
}

pub(super) const LOCAL:&str="SELECT automation_id FROM automation_schedules INDEXED BY s4b_schedules_catch_up_by_target_machine
 WHERE target_machine_id=?1 AND automation_id>?2 AND schedule_kind='s4b' AND state='active'
 AND catch_up_on_reconnect=1 AND target_central_session_id IS NULL ORDER BY automation_id LIMIT 64";
pub(super) const ATTACHED:&str="SELECT a.automation_id FROM login_machine_approvals e INDEXED BY machine_approvals_enrolled
 CROSS JOIN actor_machine_sessions s INDEXED BY actor_machine_sessions_active_by_enrollment
 CROSS JOIN automation_schedules a INDEXED BY s4b_catch_up_by_anchor
 WHERE e.machine_id=?1 AND e.state='enrolled' AND e.ended_at IS NULL
 AND s.current_enrollment_id=e.approval_id AND s.current_machine_id=?1 AND s.session_state='active' AND a.target_central_session_id=s.central_session_id
 AND a.automation_id>?2 AND a.schedule_kind='s4b' AND a.state='active' AND a.catch_up_on_reconnect=1
 ORDER BY a.automation_id LIMIT 64";
pub(super) const LATEST:&str="SELECT run_id FROM automation_schedule_runs WHERE schedule_id=?1 AND NOT EXISTS
 (SELECT 1 FROM automation_schedule_runs WHERE schedule_id=?1 AND state IN ('due','starting','retrying','running'))
 ORDER BY run_id DESC LIMIT 1";

impl<T: CentralTransaction> ScheduleService<'_, T>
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
    pub async fn trigger_reconnect_catch_up(
        &mut self,
        machine: &MachineId,
        context: &mut Context<'_>,
    ) -> Result<bool, StoreFailure> {
        let mut dirty = false;
        for statement in [LOCAL, ATTACHED] {
            let mut after = String::new();
            loop {
                let rows = query_as::<_, Candidate>(statement)
                    .bind(machine.as_str().to_owned())
                    .bind(after.clone())
                    .fetch_all(self.repository.tx.executor())
                    .await
                    .map_err(read_failure)?;
                let more = rows.len() == 64;
                for row in rows {
                    after = row.automation_id;
                    let latest = query_as::<_, LastRun>(LATEST)
                        .bind(after.clone())
                        .fetch_optional(self.repository.tx.executor())
                        .await
                        .map_err(read_failure)?;
                    let Some(last) = latest else { continue };
                    let prior = self
                        .repository
                        .run(&last.run_id)
                        .await?
                        .ok_or_else(|| corrupt("run_id"))?;
                    if !matches!(
                        prior.state,
                        ScheduleRunState::Missed {
                            reason: MissedReason::MacOffline,
                            ..
                        }
                    ) {
                        continue;
                    }
                    let entry = self
                        .repository
                        .schedule_entry(&prior.schedule_id)
                        .await?
                        .ok_or_else(|| corrupt("schedule_id"))?;
                    let mut schedule = entry.record;
                    self.repository.freeze_instruction(&mut schedule).await?;
                    if !schedule.ends_at.allows(context.now) {
                        continue;
                    }
                    if let Some(id) = &entry.target_central_session_id
                        && self
                            .repository
                            .resolve_live_session_attachment(id)
                            .await?
                            .is_none_or(|a| a.target.machine_id != *machine)
                    {
                        continue;
                    }
                    let seconds = context.now.timestamp();
                    let mark = central_engine_model::EngineTime::from_timestamp(
                        seconds - seconds.rem_euclid(300),
                        0,
                    )
                    .ok_or_else(|| corrupt("due_at"))?;
                    let run = ScheduleRunRecord::recorded(
                        crate::s4b_schedule_model::mint(context.ids)
                            .map_err(|_| StoreFailure::Unavailable)?,
                        &schedule,
                        mark,
                        ScheduleRunState::Due {},
                        context.now,
                    );
                    self.repository
                        .save_run(None, &run, entry.target_central_session_id.as_ref(), None)
                        .await?;
                    dirty = true;
                }
                if !more {
                    break;
                }
            }
        }
        Ok(dirty)
    }
}
