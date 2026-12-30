//! The portable form has no address or authority fields. The importing transaction supplies both.
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};

use crate::s4b_instructions::invalid;
use crate::s4b_schedule_errors::refusal;
use crate::s4b_schedule_model::mint;
use crate::s4b_schedule_service::visible_entry;
use crate::{
    RunTimeoutSeconds, ScheduleActor, ScheduleDefinition, ScheduleEnd, ScheduleLifecycleState,
    ScheduleRefusal, ScheduleService, ThreadOwnership, admit_schedule,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::{AutomationId, CentralSessionId};
use workspace_model::{
    PostText,
    automation_timing::TimingRule,
    s4b_schedule_wire::{
        FreshSessionLaunchConfig, InstructionId, RunSessionMode, ScheduleAnswer as Answer,
        ScheduleOperation as Op, ScheduleResult,
    },
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Header {
    kind: String,
    version: u16,
    exported_at: String,
    item_count: usize,
    digest_alg: String,
    items_sha512: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase", tag = "kind")]
enum Item {
    Instruction(Template),
    Schedule(Box<PortableSchedule>),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Template {
    source_instruction_id: InstructionId,
    name: PostText,
    revisions: Vec<Revision>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Revision {
    revision: u32,
    body: PostText,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PortableSchedule {
    source_schedule_id: AutomationId,
    ownership: ThreadOwnership,
    run_session_mode: RunSessionMode,
    fresh_launch: Option<FreshSessionLaunchConfig>,
    timing: TimingRule,
    ends_at: ScheduleEnd,
    run_timeout_seconds: RunTimeoutSeconds,
    catch_up_on_reconnect: bool,
    instruction_text: PostText,
    instruction_template_id: Option<InstructionId>,
    instruction_revision: Option<u32>,
    state: ScheduleLifecycleState,
}
fn digest(text: &str) -> String {
    format!("{:x}", Sha512::digest(text.as_bytes()))
}
fn encode(items: &[Item], now: central_engine_model::EngineTime) -> Option<String> {
    let mut lines = String::new();
    for item in items {
        lines.push_str(&serde_json::to_string(item).ok()?);
        lines.push('\n');
    }
    let header = Header {
        kind: "scheduleExportHeader".into(),
        version: 1,
        exported_at: fleet_runtime_ports::stored_values::format_utc_millis(now),
        item_count: items.len(),
        digest_alg: "sha512".into(),
        items_sha512: digest(&lines),
    };
    let text = format!("{}\n{lines}", serde_json::to_string(&header).ok()?);
    decode(&text)?;
    Some(text)
}
fn decode(text: &str) -> Option<Vec<Item>> {
    if !text.ends_with('\n') || text.contains('\r') {
        return None;
    }
    let (first, lines) = text.split_once('\n')?;
    let h: Header = serde_json::from_str(first).ok()?;
    let at = h.exported_at.parse().ok()?;
    if h.kind != "scheduleExportHeader"
        || h.version != 1
        || h.digest_alg != "sha512"
        || h.items_sha512 != digest(lines)
        || h.item_count != lines.lines().count()
        || fleet_runtime_ports::stored_values::format_utc_millis(at) != h.exported_at
    {
        return None;
    }
    lines
        .lines()
        .map(|line| serde_json::from_str(line).ok())
        .collect()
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
    pub(crate) async fn export_schedule(
        &mut self,
        actor: &ScheduleActor,
        op: &Op,
        id: &AutomationId,
        now: central_engine_model::EngineTime,
    ) -> Result<ScheduleResult, StoreFailure> {
        let central = if let ScheduleActor::Session { session } = actor {
            self.repository.live_session(session).await?
        } else {
            None
        };
        let Some(entry) = self
            .repository
            .schedule_entry(id)
            .await?
            .filter(|e| visible_entry(actor, central.as_ref(), e))
        else {
            return refusal(op, ScheduleRefusal::NotAuthorized {});
        };
        let mut s = entry.record;
        self.repository.freeze_instruction(&mut s).await?;
        let mut items = vec![];
        if let Some(key) = &s.instruction_template_id {
            let current = self
                .repository
                .template(key, None)
                .await?
                .ok_or_else(|| corrupt("instruction_template_id"))?;
            #[derive(sqlx::FromRow)]
            struct ExportRevision {
                revision: i64,
                body: String,
            }
            let rows = sqlx::query_as::<_, ExportRevision>(HISTORY)
                .bind(key.as_str().to_owned())
                .fetch_all(self.repository.tx.executor())
                .await
                .map_err(crate::s4b_schedule_repository::read_failure)?;
            let mut revisions = Vec::with_capacity(rows.len());
            for (offset, row) in rows.into_iter().enumerate() {
                let revision = u32::try_from(row.revision).map_err(|_| corrupt("revision"))?;
                if usize::try_from(revision).ok() != Some(offset + 1) {
                    return Err(corrupt("revision"));
                }
                revisions.push(Revision {
                    revision,
                    body: row.body.try_into().map_err(|_| corrupt("body"))?,
                });
            }
            if revisions
                .last()
                .is_none_or(|last| last.revision != current.revision)
            {
                return Err(corrupt("current_revision"));
            }
            items.push(Item::Instruction(Template {
                source_instruction_id: key.clone(),
                name: current.name,
                revisions,
            }));
        }
        items.push(Item::Schedule(Box::new(PortableSchedule {
            source_schedule_id: id.clone(),
            ownership: s.ownership,
            run_session_mode: s.run_session_mode,
            fresh_launch: s.fresh_launch,
            timing: s.timing,
            ends_at: s.ends_at,
            run_timeout_seconds: s.run_timeout,
            catch_up_on_reconnect: s.catch_up_on_reconnect,
            instruction_text: s.instruction,
            instruction_template_id: s.instruction_template_id,
            instruction_revision: s.instruction_revision,
            state: ScheduleLifecycleState::Disabled,
        })));
        let Some(jsonl) = encode(&items, now) else {
            return invalid(op);
        };
        Ok(ScheduleResult::Answered(Answer::Exported {
            schedule_id: id.clone(),
            jsonl,
        }))
    }

    pub(crate) async fn import_schedules(
        &mut self,
        actor: &ScheduleActor,
        op: &Op,
        context: &mut Context<'_>,
        central: Option<&CentralSessionId>,
    ) -> Result<ScheduleResult, StoreFailure> {
        let Op::Import {
            target,
            operation_id,
            jsonl,
        } = op
        else {
            return invalid(op);
        };
        let Some(items) = decode(jsonl) else {
            return invalid(op);
        };
        let existing = self.repository.schedules_on_target(target, central).await?;
        let mut templates = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut schedules = Vec::new();
        for item in items {
            match item {
                Item::Instruction(template) => {
                    if !schedules.is_empty()
                        || template.revisions.is_empty()
                        || template
                            .revisions
                            .iter()
                            .enumerate()
                            .any(|(i, r)| usize::try_from(r.revision).ok() != Some(i + 1))
                    {
                        return invalid(op);
                    }
                    let id: InstructionId =
                        mint(context.ids).map_err(|_| StoreFailure::Unavailable)?;
                    if templates
                        .insert(template.source_instruction_id.clone(), (id, template))
                        .is_some()
                    {
                        return invalid(op);
                    }
                }
                Item::Schedule(s) => {
                    if s.state != ScheduleLifecycleState::Disabled
                        || !seen.insert(s.source_schedule_id)
                    {
                        return invalid(op);
                    }
                    let definition = ScheduleDefinition {
                        caller: actor.clone(),
                        target: target.clone(),
                        ownership: s.ownership,
                        timing: s.timing,
                        instruction: s.instruction_text,
                        run_timeout: s.run_timeout_seconds,
                        ends_at: s.ends_at,
                    };
                    let mut record = match admit_schedule(
                        definition,
                        existing.iter().chain(schedules.iter()),
                        context,
                    ) {
                        Ok(record) => record,
                        Err(error) => return refusal(op, error),
                    };
                    record.state = ScheduleLifecycleState::Disabled;
                    record.next_due_at = None;
                    record.catch_up_on_reconnect = s.catch_up_on_reconnect;
                    record.run_session_mode = s.run_session_mode;
                    record.fresh_launch = s.fresh_launch;
                    if record.fresh_launch.is_some()
                        && !self.may_launch_child(actor, target, central).await?
                    {
                        return refusal(op, ScheduleRefusal::NotAuthorized {});
                    }
                    record.instruction_revision = s.instruction_revision;
                    if let Some(key) = s.instruction_template_id {
                        let Some((new_id, template)) = templates.get(&key) else {
                            return invalid(op);
                        };
                        let revision = match s.instruction_revision {
                            None => template.revisions.last(),
                            Some(n) => usize::try_from(n)
                                .ok()
                                .and_then(|n| n.checked_sub(1))
                                .and_then(|i| template.revisions.get(i)),
                        };
                        if revision.is_none_or(|r| r.body != record.instruction) {
                            return invalid(op);
                        }
                        record.instruction_template_id = Some(new_id.clone());
                    }
                    if record.check().is_err() {
                        return invalid(op);
                    }
                    schedules.push(record);
                }
            }
        }
        if schedules.is_empty() {
            return invalid(op);
        }
        // Only storage errors can escape after this point. The caller rolls the loan back on error.
        for (id, template) in templates.into_values() {
            let count = template
                .revisions
                .last()
                .ok_or_else(|| corrupt("revision"))?
                .revision;
            self.insert_template(&id, &template.name, actor, count, context)
                .await?;
            for revision in template.revisions {
                self.insert_revision(&id, revision.revision, &revision.body, actor, context)
                    .await?;
            }
        }
        let mut schedule_ids = Vec::new();
        for schedule in schedules {
            self.repository
                .save_schedule(None, &schedule, central)
                .await?;
            schedule_ids.push(schedule.schedule_id);
        }
        Ok(ScheduleResult::Answered(Answer::Imported {
            operation_id: operation_id.clone(),
            schedule_ids,
        }))
    }
}

pub(super) const HISTORY: &str = "SELECT revision,body FROM automation_instruction_revisions WHERE instruction_id=? ORDER BY revision";
