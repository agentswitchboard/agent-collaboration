#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Reads visible schedules and frozen runs by key or by bounded keyset page.

use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde::Serialize;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use workspace_model::s4b_schedule_wire::{
    MAX_RUN_LIST_PAGE_BYTES, MAX_SCHEDULE_LIST_PAGE_BYTES, ScheduleAnswer, ScheduleErrorCode,
    ScheduleOperation, ScheduleResult,
};

use crate::ScheduleActor;
use crate::s4b_schedule_errors::not_found;
use crate::s4b_schedule_repository::{RunListRead, ScheduleListRead, Visibility};
use crate::s4b_schedule_service::{ScheduleService, visible_entry};
use crate::s4b_schedule_store_rows::token;
use crate::s4b_schedule_views::{creator_from_view, run_state_tag, run_summary, schedule_summary};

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
    pub(crate) async fn read(
        &mut self,
        now: central_engine_model::EngineTime,
        actor: &ScheduleActor,
        operation: &ScheduleOperation,
    ) -> Result<ScheduleResult, StoreFailure> {
        use ScheduleOperation as Op;
        let caller_central = match actor {
            ScheduleActor::Session { session } => self.repository.live_session(session).await?,
            ScheduleActor::Person { .. } | ScheduleActor::Owner { .. } => None,
        };
        let answer = match operation {
            Op::ShowInstruction { .. }
            | Op::ListInstructions { .. }
            | Op::ListInstructionRevisions { .. }
            | Op::Export { .. } => return self.read_library(actor, operation, now).await,
            Op::CreateInstruction { .. }
            | Op::UpdateInstructionTemplate { .. }
            | Op::Import { .. } => return Err(corrupt("schedule read")),
            Op::Show { schedule_id } => {
                let Some(mut entry) = self
                    .repository
                    .schedule_entry(schedule_id)
                    .await?
                    .filter(|entry| visible_entry(actor, caller_central.as_ref(), entry))
                else {
                    return not_found(operation, ScheduleErrorCode::ScheduleNotFound);
                };
                self.repository
                    .freeze_instruction(&mut entry.record)
                    .await?;
                ScheduleAnswer::Shown {
                    schedule: Box::new(schedule_summary(&entry.record)?),
                    instruction: entry.record.instruction,
                }
            }
            Op::RunShow { run_id } => {
                let Some(run) = self.repository.run(run_id.as_str()).await? else {
                    return not_found(operation, ScheduleErrorCode::RunNotFound);
                };
                let Some(_) = self
                    .repository
                    .schedule_entry(&run.schedule_id)
                    .await?
                    .filter(|entry| visible_entry(actor, caller_central.as_ref(), entry))
                else {
                    return not_found(operation, ScheduleErrorCode::RunNotFound);
                };
                ScheduleAnswer::RunShown {
                    run: Box::new(run_summary(&run)?),
                    frozen_instruction: run.instruction_text,
                }
            }
            Op::List {
                state,
                target,
                creator,
                limit,
                after_schedule_id,
            } => {
                let target_central_session_id = match target {
                    Some(target) => self.repository.live_session(target).await?,
                    None => None,
                };
                let rows = self
                    .repository
                    .list_schedules(ScheduleListRead {
                        visibility: Visibility::for_actor(actor, caller_central)?,
                        after: after_schedule_id.as_ref(),
                        state: state.map(|state| token(&state, "state")).transpose()?,
                        target: target.as_ref(),
                        target_central_session_id,
                        creator: creator.as_ref().map(creator_from_view),
                        limit: i64::from(limit.get()) + 1,
                    })
                    .await?;
                let (schedules, more) = bounded_page(
                    rows.iter().map(schedule_summary),
                    usize::from(limit.get()),
                    MAX_SCHEDULE_LIST_PAGE_BYTES,
                )?;
                let next_after_schedule_id = if more {
                    schedules.last().map(|last| last.schedule_id().clone())
                } else {
                    None
                };
                ScheduleAnswer::Listed {
                    limit: *limit,
                    after_schedule_id: after_schedule_id.clone(),
                    schedules,
                    next_after_schedule_id,
                }
            }
            Op::RunsList {
                schedule_id,
                state,
                limit,
                after_run_id,
            } => {
                let rows = self
                    .repository
                    .list_runs(RunListRead {
                        visibility: Visibility::for_actor(actor, caller_central)?,
                        after: after_run_id.as_ref(),
                        schedule: schedule_id.as_ref(),
                        state: state.map(run_state_tag),
                        limit: i64::from(limit.get()) + 1,
                    })
                    .await?;
                let (runs, more) = bounded_page(
                    rows.iter().map(run_summary),
                    usize::from(limit.get()),
                    MAX_RUN_LIST_PAGE_BYTES,
                )?;
                let next_after_run_id = if more {
                    runs.last().map(|last| last.run_id().clone())
                } else {
                    None
                };
                ScheduleAnswer::RunsListed {
                    limit: *limit,
                    after_run_id: after_run_id.clone(),
                    runs,
                    next_after_run_id,
                }
            }
            Op::Create { .. }
            | Op::UpdateInstruction { .. }
            | Op::UpdateTiming { .. }
            | Op::UpdateTimeout { .. }
            | Op::Disable { .. }
            | Op::Enable { .. } => {
                return Err(corrupt("schedule read"));
            }
        };
        Ok(ScheduleResult::Answered(answer))
    }
}

fn bounded_page<View: Serialize>(
    candidates: impl Iterator<Item = Result<View, StoreFailure>>,
    limit: usize,
    max_bytes: usize,
) -> Result<(Vec<View>, bool), StoreFailure> {
    // The list envelope contains its kind, limit, and at most two UUID strings.
    const PAGE_ENVELOPE_BYTES: usize = 256;
    let mut bytes = PAGE_ENVELOPE_BYTES;
    let mut page = Vec::new();
    for candidate in candidates {
        if page.len() == limit {
            return Ok((page, true));
        }
        let candidate = candidate?;
        let item_bytes = serde_json::to_vec(&candidate)
            .map_err(|_| corrupt("schedule list item"))?
            .len()
            + 1;
        if bytes.saturating_add(item_bytes) > max_bytes {
            if page.is_empty() {
                return Err(corrupt("schedule list item size"));
            }
            return Ok((page, true));
        }
        bytes += item_bytes;
        page.push(candidate);
    }
    Ok((page, false))
}
