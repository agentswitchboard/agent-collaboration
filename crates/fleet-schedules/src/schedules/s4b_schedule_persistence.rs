use super::{ScheduleRepository, require_one, session_bindings};
use central_engine_model::StateTag;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type, query};
use workspace_ids::CentralSessionId;

use crate::s4b_due_entries::{keep_due, projected_run_due, s4b_run_due_key, s4b_schedule_due_key};
use crate::s4b_schedule_store_rows::{
    DispatchedRunAttachment, creator_key, json, stored_expiry, token,
};
use crate::{ScheduleRecord, ScheduleRunRecord};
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
            query(crate::s4b_schedule_writes::EDIT_SCHEDULE)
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
                .bind(json(&next.timing, "timing_rule")?)
                .bind(format_utc_millis(next.anchor_at))
                .bind(stored_expiry(next.ends_at, next.anchor_at))
                .bind(json(&next.ends_at, "ends_at_json")?)
                .bind(json(&prior.timing, "timing_rule")?)
                .bind(format_utc_millis(prior.anchor_at))
                .bind(json(&prior.ends_at, "ends_at_json")?)
                .bind(
                    next.instruction_template_id
                        .as_ref()
                        .map(|id| id.as_str().to_owned()),
                )
                .bind(next.instruction_revision.map(i64::from))
                .execute(self.tx.executor())
                .await
        } else {
            query(crate::s4b_schedule_writes::CREATE_SCHEDULE)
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
                .bind(next.run_session_mode.stored().to_owned())
                .bind(i64::from(next.catch_up_on_reconnect))
                .bind(
                    next.fresh_launch
                        .as_ref()
                        .map(|config| json(config, "fresh_launch_json"))
                        .transpose()?,
                )
                .bind(
                    next.instruction_template_id
                        .as_ref()
                        .map(|id| id.as_str().to_owned()),
                )
                .bind(next.instruction_revision.map(i64::from))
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
            query(crate::s4b_schedule_writes::SETTLE_RUN)
                .bind(retries)
                .bind(state)
                .bind(detail)
                .bind(dispatched_machine)
                .bind(dispatched_session)
                .bind(dispatched_enrollment)
                .bind(dispatched_generation)
                .bind(next.run_session_id.as_ref().map(|v| v.as_str().to_owned()))
                .bind(next.run_summary.as_ref().map(|v| v.as_str().to_owned()))
                .bind(updated)
                .bind(next.run_id.as_str().to_owned())
                .bind(json(&prior.state, "state_json")?)
                .bind(format_utc_millis(prior.updated_at))
                .execute(self.tx.executor())
                .await
        } else {
            query(crate::s4b_schedule_writes::RECORD_RUN)
                .bind(next.run_id.as_str().to_owned())
                .bind(next.schedule_id.as_str().to_owned())
                .bind(next.instruction_text.as_str().to_owned())
                .bind(next.target.machine_id.as_str().to_owned())
                .bind(next.target.session_id.as_str().to_owned())
                .bind(target_central_session_id.map(|id| id.as_str().to_owned()))
                .bind(dispatched_machine)
                .bind(dispatched_session)
                .bind(dispatched_enrollment)
                .bind(dispatched_generation)
                .bind(i64::from(next.effective_timeout.seconds()))
                .bind(format_utc_millis(next.due_at))
                .bind(retries)
                .bind(state)
                .bind(detail)
                .bind(format_utc_millis(next.created_at))
                .bind(updated)
                .execute(self.tx.executor())
                .await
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
}
