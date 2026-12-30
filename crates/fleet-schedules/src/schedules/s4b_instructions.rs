//! Templates and revisions share the schedule command's organization transaction.
use crate::s4b_schedule_repository::read_failure;
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type, query_as};

use crate::s4b_schedule_errors::refusal;
use crate::s4b_schedule_model::mint;
use crate::s4b_schedule_repository::{ScheduleRepository, require_one};
use crate::s4b_schedule_store_rows::{creator_key, decode_json, json};
use crate::{ScheduleActor, ScheduleCreator, ScheduleRecord, ScheduleRefusal, ScheduleService};
use fleet_runtime_ports::stored_values::format_utc_millis;
use sqlx::query;
use workspace_model::{
    PostText,
    s4b_schedule_wire::{
        InstructionId, InstructionView, RevisionId, ScheduleAnswer as Answer,
        ScheduleOperation as Op, ScheduleResult,
    },
};

#[derive(sqlx::FromRow)]
struct Body {
    instruction_id: String,
    name: String,
    creator_json: String,
    created_by_key: String,
    revision: i64,
    body: String,
}
fn view(row: Body) -> Result<InstructionView, StoreFailure> {
    let creator: ScheduleCreator = decode_json(&row.creator_json, "creator_json")?;
    if creator_key(&creator)? != row.created_by_key || row.revision <= 0 {
        return Err(corrupt("instruction"));
    }
    Ok(InstructionView {
        instruction_id: row
            .instruction_id
            .try_into()
            .map_err(|_| corrupt("instruction_id"))?,
        name: row.name.try_into().map_err(|_| corrupt("name"))?,
        body: row.body.try_into().map_err(|_| corrupt("body"))?,
        revision: row.revision.try_into().map_err(|_| corrupt("revision"))?,
        creator: decode_json(&row.creator_json, "creator_json")?,
    })
}

#[derive(sqlx::FromRow)]
struct Key {
    #[sqlx(rename = "instruction_id")]
    _instruction_id: String,
}
pub(super) const READ_BODY: &str = "SELECT i.instruction_id,i.name,i.creator_json,i.created_by_key,r.revision,r.body FROM automation_instructions i JOIN automation_instruction_revisions r ON r.instruction_id=i.instruction_id AND r.revision=coalesce(?2,i.current_revision) WHERE i.instruction_id=?1";
pub(super) const VISIBLE: &str = "SELECT instruction_template_id AS instruction_id FROM automation_schedules WHERE instruction_template_id=?1 AND schedule_kind='s4b' AND (created_by_key=?2 OR (target_machine_id=?3 AND target_session_id=?4) OR target_central_session_id=?5) LIMIT 1";
pub(super) const LIST: &str = "SELECT i.instruction_id,i.name,i.creator_json,i.created_by_key,r.revision,r.body FROM automation_instructions i JOIN automation_instruction_revisions r ON r.instruction_id=i.instruction_id AND r.revision=i.current_revision WHERE i.instruction_id>?1 ORDER BY i.instruction_id LIMIT ?2";
pub(super) const LIST_VISIBLE:&str="WITH visible AS (SELECT instruction_id FROM automation_instructions WHERE created_by_key=?1 AND instruction_id>?5
 UNION SELECT instruction_template_id FROM automation_schedules WHERE created_by_key=?1 AND instruction_template_id>?5
 UNION SELECT instruction_template_id FROM automation_schedules WHERE target_machine_id=?2 AND target_session_id=?3 AND instruction_template_id>?5
 UNION SELECT instruction_template_id FROM automation_schedules WHERE target_central_session_id=?4 AND instruction_template_id>?5
 ORDER BY 1 LIMIT ?6) SELECT i.instruction_id,i.name,i.creator_json,i.created_by_key,r.revision,r.body FROM visible JOIN automation_instructions i USING(instruction_id) JOIN automation_instruction_revisions r ON r.instruction_id=i.instruction_id AND r.revision=i.current_revision ORDER BY i.instruction_id";
pub(super) const REVISIONS: &str = "SELECT i.instruction_id,i.name,i.creator_json,i.created_by_key,r.revision,r.body FROM automation_instructions i JOIN automation_instruction_revisions r ON r.instruction_id=i.instruction_id WHERE i.instruction_id=?1 AND r.revision>?2 ORDER BY r.revision LIMIT ?3";
pub(super) fn invalid(operation: &Op) -> Result<ScheduleResult, StoreFailure> {
    refusal(operation, ScheduleRefusal::invalid("instruction"))
}
fn denied(operation: &Op) -> Result<ScheduleResult, StoreFailure> {
    refusal(operation, ScheduleRefusal::NotAuthorized {})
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
    pub(crate) async fn template(
        &mut self,
        id: &InstructionId,
        revision: Option<u32>,
    ) -> Result<Option<InstructionView>, StoreFailure> {
        let Some(row) = query_as::<_, Body>(READ_BODY)
            .bind(id.as_str().to_owned())
            .bind(revision.map(i64::from))
            .fetch_optional(self.tx.executor())
            .await
            .map_err(read_failure)?
        else {
            return Ok(None);
        };
        view(row).map(Some)
    }
    pub(crate) async fn freeze_instruction(
        &mut self,
        schedule: &mut ScheduleRecord,
    ) -> Result<(), StoreFailure> {
        if let Some(id) = &schedule.instruction_template_id {
            schedule.instruction = self
                .template(id, schedule.instruction_revision)
                .await?
                .ok_or_else(|| corrupt("instruction_template_id"))?
                .body;
        }
        Ok(())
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
    async fn visibility_keys(
        &mut self,
        actor: &ScheduleActor,
    ) -> Result<(String, Option<String>, Option<String>, Option<String>), StoreFailure> {
        let key = creator_key(&actor.as_creator())?;
        if let ScheduleActor::Session { session } = actor {
            return Ok((
                key,
                Some(session.machine_id.as_str().to_owned()),
                Some(session.session_id.as_str().to_owned()),
                self.repository
                    .live_session(session)
                    .await?
                    .map(|id| id.as_str().to_owned()),
            ));
        }
        Ok((key, None, None, None))
    }
    async fn readable(
        &mut self,
        actor: &ScheduleActor,
        view: &InstructionView,
    ) -> Result<bool, StoreFailure> {
        if matches!(actor, ScheduleActor::Owner { .. })
            || actor.as_creator() == crate::s4b_schedule_views::creator_from_view(&view.creator)
        {
            return Ok(true);
        }
        let (key, machine, session, central) = self.visibility_keys(actor).await?;
        Ok(query_as::<_, Key>(VISIBLE)
            .bind(view.instruction_id.as_str().to_owned())
            .bind(key)
            .bind(machine)
            .bind(session)
            .bind(central)
            .fetch_optional(self.repository.tx.executor())
            .await
            .map_err(read_failure)?
            .is_some())
    }
    pub(crate) async fn bind_instruction(
        &mut self,
        schedule: &mut ScheduleRecord,
        actor: &ScheduleActor,
        op: &Op,
    ) -> Result<Option<ScheduleResult>, StoreFailure> {
        let Some(id) = &schedule.instruction_template_id else {
            return if schedule.instruction_revision.is_some() {
                invalid(op).map(Some)
            } else {
                Ok(None)
            };
        };
        let Some(view) = self
            .repository
            .template(id, schedule.instruction_revision)
            .await?
        else {
            return denied(op).map(Some);
        };
        let creator = crate::s4b_schedule_views::creator_from_view(&view.creator);
        let authorized = creator == schedule.creator
            || matches!(&creator,ScheduleCreator::Session{session} if session==&schedule.target)
            || (matches!(actor, ScheduleActor::Owner { .. }) && creator == actor.as_creator());
        if !self.readable(actor, &view).await?
            || schedule.instruction_revision.is_none() && !authorized
        {
            return denied(op).map(Some);
        }
        schedule.instruction = view.body;
        Ok(None)
    }
    pub(crate) async fn insert_template(
        &mut self,
        id: &InstructionId,
        name: &PostText,
        actor: &ScheduleActor,
        count: u32,
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        let creator = actor.as_creator();
        require_one::<T>(
            query(crate::s4b_schedule_writes::CREATE_TEMPLATE)
                .bind(id.as_str().to_owned())
                .bind(name.as_str().to_owned())
                .bind(json(&creator, "creator_json")?)
                .bind(creator_key(&creator)?)
                .bind(i64::from(count))
                .bind(format_utc_millis(context.now))
                .execute(self.repository.tx.executor())
                .await,
        )
    }
    pub(crate) async fn insert_revision(
        &mut self,
        id: &InstructionId,
        revision: u32,
        body: &PostText,
        actor: &ScheduleActor,
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        let revision_id: RevisionId = mint(context.ids).map_err(|_| StoreFailure::Unavailable)?;
        require_one::<T>(
            query(crate::s4b_schedule_writes::APPEND_REVISION)
                .bind(revision_id.as_str().to_owned())
                .bind(id.as_str().to_owned())
                .bind(i64::from(revision))
                .bind(body.as_str().to_owned())
                .bind(json(&actor.as_creator(), "author_json")?)
                .bind(format_utc_millis(context.now))
                .execute(self.repository.tx.executor())
                .await,
        )
    }
    pub(crate) async fn revise_template(
        &mut self,
        actor: &ScheduleActor,
        op: &Op,
        context: &mut Context<'_>,
    ) -> Result<ScheduleResult, StoreFailure> {
        let (id, revision, body, operation_id) = if let Op::CreateInstruction {
            operation_id,
            name,
            body,
        } = op
        {
            let id = mint(context.ids).map_err(|_| StoreFailure::Unavailable)?;
            self.insert_template(&id, name, actor, 1, context).await?;
            (id, 1, body, operation_id.clone())
        } else if let Op::UpdateInstructionTemplate {
            operation_id,
            instruction_id,
            body,
        } = op
        {
            let Some(existing) = self.repository.template(instruction_id, None).await? else {
                return denied(op);
            };
            if !matches!(actor, ScheduleActor::Owner { .. })
                && actor.as_creator()
                    != crate::s4b_schedule_views::creator_from_view(&existing.creator)
            {
                return denied(op);
            }
            let Some(next) = existing.revision.checked_add(1) else {
                return invalid(op);
            };
            require_one::<T>(
                query(crate::s4b_schedule_writes::ADVANCE_TEMPLATE)
                    .bind(i64::from(next))
                    .bind(format_utc_millis(context.now))
                    .bind(instruction_id.as_str().to_owned())
                    .bind(i64::from(existing.revision))
                    .execute(self.repository.tx.executor())
                    .await,
            )?;
            (instruction_id.clone(), next, body, operation_id.clone())
        } else {
            return Err(corrupt("instruction operation"));
        };
        self.insert_revision(&id, revision, body, actor, context)
            .await?;
        let instruction = self
            .repository
            .template(&id, None)
            .await?
            .ok_or_else(|| corrupt("instruction_id"))?;
        Ok(ScheduleResult::Answered(if revision == 1 {
            Answer::InstructionCreated {
                operation_id,
                instruction,
            }
        } else {
            Answer::InstructionRevised {
                operation_id,
                instruction,
            }
        }))
    }

    pub(crate) async fn read_library(
        &mut self,
        actor: &ScheduleActor,
        op: &Op,
        now: central_engine_model::EngineTime,
    ) -> Result<ScheduleResult, StoreFailure> {
        if let Op::Export { schedule_id } = op {
            return self.export_schedule(actor, op, schedule_id, now).await;
        }
        if let Op::ListInstructions {
            after_instruction_id,
            limit,
        } = op
        {
            let after = after_instruction_id
                .as_ref()
                .map_or("", InstructionId::as_str)
                .to_owned();
            let count = i64::from(limit.get()) + 1;
            let mut keys = if matches!(actor, ScheduleActor::Owner { .. }) {
                query_as::<_, Body>(LIST)
                    .bind(after)
                    .bind(count)
                    .fetch_all(self.repository.tx.executor())
                    .await
            } else {
                let (key, machine, session, central) = self.visibility_keys(actor).await?;
                query_as::<_, Body>(LIST_VISIBLE)
                    .bind(key)
                    .bind(machine)
                    .bind(session)
                    .bind(central)
                    .bind(after)
                    .bind(count)
                    .fetch_all(self.repository.tx.executor())
                    .await
            }
            .map_err(read_failure)?;
            let more = keys.len() > usize::from(limit.get());
            keys.truncate(usize::from(limit.get()));
            let instructions = keys.into_iter().map(view).collect::<Result<Vec<_>, _>>()?;
            let next_after_instruction_id = instructions
                .last()
                .filter(|_| more)
                .map(|row| row.instruction_id.clone());
            return Ok(ScheduleResult::Answered(Answer::InstructionsListed {
                instructions,
                next_after_instruction_id,
            }));
        }
        let (id, revision) = if let Op::ShowInstruction {
            instruction_id,
            revision,
        } = op
        {
            (instruction_id, *revision)
        } else if let Op::ListInstructionRevisions { instruction_id, .. } = op {
            (instruction_id, None)
        } else {
            return Err(corrupt("instruction read"));
        };
        let Some(view) = self.repository.template(id, revision).await? else {
            return denied(op);
        };
        if !self.readable(actor, &view).await? {
            return denied(op);
        }
        if let Op::ListInstructionRevisions {
            after_revision,
            limit,
            ..
        } = op
        {
            let mut rows = query_as::<_, Body>(REVISIONS)
                .bind(id.as_str().to_owned())
                .bind(i64::from(after_revision.unwrap_or_default()))
                .bind(i64::from(limit.get()) + 1)
                .fetch_all(self.repository.tx.executor())
                .await
                .map_err(read_failure)?;
            let more = rows.len() > usize::from(limit.get());
            rows.truncate(usize::from(limit.get()));
            let revisions = rows
                .into_iter()
                .map(self::view)
                .collect::<Result<Vec<_>, _>>()?;
            let next_after_revision = revisions.last().filter(|_| more).map(|r| r.revision);
            return Ok(ScheduleResult::Answered(Answer::RevisionsListed {
                revisions,
                next_after_revision,
            }));
        }
        Ok(ScheduleResult::Answered(Answer::InstructionShown {
            instruction: view,
        }))
    }
}
