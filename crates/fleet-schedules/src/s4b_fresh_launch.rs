//! Validate the anchor under the same transaction as the run. Only the non-secret
//! operation identity survives an ambiguous send or Central restart.
use crate::s4b_schedule_model::mint;
use crate::s4b_schedule_repository::{ScheduleRepository, read_failure};
use crate::{DispatchedRunAttachment, RunStart, ScheduleActor, ScheduleService};
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type, query_as};
use workspace_ids::{CentralSessionId, ChangeId, SessionRef, WorkspaceId};
use workspace_model::s4b_schedule_wire::{FreshSessionLaunchConfig, OperationId};

pub struct FreshLaunchFacts {
    pub parent: CentralSessionId,
    pub attachment: DispatchedRunAttachment,
    pub workspace: WorkspaceId,
    pub config: FreshSessionLaunchConfig,
    pub operation_id: OperationId,
}
#[derive(sqlx::FromRow)]
struct Anchor {
    workspace_id: String,
}
pub(crate) const ANCHOR:&str="SELECT s.workspace_id FROM actor_machine_sessions s
 JOIN directory_workspaces w ON w.workspace_id=s.workspace_id AND w.state='active'
 JOIN login_machine_approvals e ON e.approval_id=s.current_enrollment_id AND e.machine_id=s.current_machine_id
 JOIN login_machine_allowances a ON a.machine_id=s.current_machine_id AND a.workspace_id=s.workspace_id
 WHERE s.central_session_id=? AND s.session_kind='ordinary' AND s.session_state='active'
 AND e.state='enrolled' AND e.ended_at IS NULL AND a.state='active' AND a.allowance_generation>0";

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
    pub(crate) async fn anchor_workspace(
        &mut self,
        parent: Option<&CentralSessionId>,
    ) -> Result<Option<WorkspaceId>, StoreFailure> {
        let Some(parent) = parent else {
            return Ok(None);
        };
        query_as::<_, Anchor>(ANCHOR)
            .bind(parent.as_str().to_owned())
            .fetch_optional(self.tx.executor())
            .await
            .map_err(read_failure)?
            .map(|row| {
                row.workspace_id
                    .parse()
                    .map_err(|_| corrupt("workspace_id"))
            })
            .transpose()
    }
}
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
    pub(crate) async fn may_launch_child(
        &mut self,
        actor: &ScheduleActor,
        target: &SessionRef,
        parent: Option<&CentralSessionId>,
    ) -> Result<bool, StoreFailure> {
        if self.repository.anchor_workspace(parent).await?.is_none() {
            return Ok(false);
        }
        Ok(match actor {
            ScheduleActor::Owner { .. } => true,
            ScheduleActor::Person { .. } => false,
            ScheduleActor::Session { session } => {
                session == target || self.repository.live_session(session).await?.as_ref() == parent
            }
        })
    }
    pub async fn prepare_fresh_launch(
        &mut self,
        start: &RunStart,
        attachment: Option<&DispatchedRunAttachment>,
        context: &mut Context<'_>,
    ) -> Result<Option<FreshLaunchFacts>, StoreFailure> {
        let entry = self
            .repository
            .schedule_entry(&start.schedule_id)
            .await?
            .ok_or_else(|| corrupt("schedule_id"))?;
        let Some(config) = entry.record.fresh_launch else {
            return Ok(None);
        };
        let parent = entry
            .target_central_session_id
            .ok_or_else(|| corrupt("target_central_session_id"))?;
        let attachment = attachment
            .filter(|a| a.target == start.target)
            .ok_or_else(|| corrupt("dispatched_machine_id"))?
            .clone();
        let workspace = self
            .repository
            .anchor_workspace(Some(&parent))
            .await?
            .ok_or(StoreFailure::Unavailable)?;
        let key = format!("fresh_launch_{}", start.attempt.get());
        let operation_id = match self.repository.recorded_report(&start.run_id, &key).await? {
            Some(raw) => crate::s4b_schedule_store_rows::decode_json(&raw, "launch_operation_id")?,
            None if start.recovery => return Err(corrupt("launch_operation_id")),
            None => {
                let id: OperationId = mint(context.ids).map_err(|_| StoreFailure::Unavailable)?;
                let event: ChangeId = mint(context.ids).map_err(|_| StoreFailure::Unavailable)?;
                let payload = crate::s4b_schedule_store_rows::json(&id, "launch_operation_id")?;
                self.repository
                    .save_report(
                        &start.run_id,
                        key,
                        payload,
                        context.now,
                        event.as_str().to_owned(),
                    )
                    .await?;
                id
            }
        };
        Ok(Some(FreshLaunchFacts {
            parent,
            attachment,
            workspace,
            config,
            operation_id,
        }))
    }
}
