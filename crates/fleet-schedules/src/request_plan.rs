use crate::stored_rows::decode_automations;
use central_storage::{ReadOutcome, Statement, StoreFailure};
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};
use fleet_runtime_ports::guarded_statements::{exact, text};
use fleet_runtime_ports::stored_values::{encode_json, format_utc_millis};
use mail::{CentralMailAnswer as Answer, CentralMailRefusal as Refusal};
use workspace_ids::{AutomationId, SessionRef};
use workspace_model::automation_timing::TimingRule;
use workspace_model::{PostText, Timestamp, central_mail as mail};
/// Storage failures are outer errors and retained refusals are inner results.
/// The caller owns admission and commit.
type SchedulePlan = Result<
    Result<(fleet_engine::DueWritePlan, mail::CentralMailAnswer), mail::CentralMailRefusal>,
    StoreFailure,
>;

pub fn plan_set_automation(
    target: &SessionRef,
    timing: &TimingRule,
    body: &PostText,
    now: Timestamp,
    mint: impl FnOnce() -> Result<AutomationId, StoreFailure>,
) -> SchedulePlan {
    let at = || text(format_utc_millis(now));
    let first = match crate::timing::first_due(timing, now) {
        Ok(Some(first)) => first,
        Ok(None) | Err(workspace_model::automation_timing::TimingError::OutOfRange) => {
            return Ok(Err(Refusal::NoOccurrence));
        }
        Err(_) => {
            return Ok(Err(Refusal::InvalidInput {
                field: "timing".to_owned(),
            }));
        }
    };
    let Some(expires_at) = fleet_timer_policy::lifetime_end(now) else {
        return Ok(Err(Refusal::TimeOutOfRange {
            field: "anchorAt".to_owned(),
        }));
    };
    if first > expires_at {
        return Ok(Err(Refusal::TimingViolation {
            field: match timing {
                TimingRule::At { .. } => "timing.at",
                TimingRule::After { .. } | TimingRule::Interval { .. } => "timing.seconds",
                TimingRule::Cron { .. } => "timing.expression",
            }
            .to_owned(),
            requirement: mail::TimingRequirement::WithinSevenDays,
        }));
    }
    let Some(anchor) = central_engine_model::aligned_at_or_after(now, 300) else {
        return Ok(Err(Refusal::TimeOutOfRange {
            field: "anchorAt".to_owned(),
        }));
    };
    let id: AutomationId = mint()?;
    let statements = vec![exact(
        "INSERT INTO automation_schedules(automation_id,target,timing_rule,anchor_at,expires_at,evaluated_through_at,text,next_due_at,state,created_at,updated_at) VALUES (?,?,?,?,?,NULL,?,?,'active',?,?)",
        vec![
            text(&id),
            encode_json(target, "mail JSON")?,
            encode_json(timing, "mail JSON")?,
            text(format_utc_millis(anchor)),
            text(format_utc_millis(expires_at)),
            text(body.as_str()),
            text(format_utc_millis(first)),
            at(),
            at(),
        ],
    )];
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(plan_due_table_change(
        &DueTableChange::PublishItem(DueOwnerTiming::at(
            DueItemKey {
                kind: DueKind::AutomationTimer,
                subject: central_engine_model::InstanceKey(id.to_string()),
            },
            first,
        )?),
        now,
    )?);
    Ok(Ok((
        statements,
        Answer::AutomationSet {
            automation_id: id,
            next_due_at: Some(first),
            state: mail::AutomationState::Active,
        },
    )))
}

pub fn disable_automation_read(automation_id: &AutomationId) -> Statement {
    Statement {
        sql: "SELECT automation_id,target,timing_rule,anchor_at,expires_at,evaluated_through_at,text,next_due_at,state,created_at FROM automation_schedules WHERE automation_id=? AND schedule_kind='timer'",
        args: vec![text(automation_id)],
    }
}

pub fn plan_disable_automation(
    automation_id: &AutomationId,
    now: Timestamp,
    rows: &ReadOutcome,
) -> SchedulePlan {
    let at = || text(format_utc_millis(now));
    let rows = decode_automations(rows)?;
    let Some(row) = rows.first() else {
        return Ok(Err(Refusal::AutomationNotFound {
            automation_id: automation_id.clone(),
        }));
    };
    if row.state == mail::AutomationState::Done {
        return Ok(Err(Refusal::AutomationAlreadyDone {
            automation_id: automation_id.clone(),
        }));
    }
    let mut statements = if row.state == mail::AutomationState::Disabled {
        vec![]
    } else {
        vec![exact(
            "UPDATE automation_schedules SET state='disabled',updated_at=? WHERE automation_id=? AND state='active' AND schedule_kind='timer'",
            vec![at(), text(automation_id)],
        )]
    };
    statements.push(fleet_engine::plan_attempt_delete(
        &fleet_contracts::EngineSubject {
            kind: central_engine_model::MachineKind("automation_timer"),
            key: central_engine_model::InstanceKey(automation_id.to_string()),
        },
    ));
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(plan_due_table_change(
        &DueTableChange::RemoveItem(DueItemKey {
            kind: DueKind::AutomationTimer,
            subject: central_engine_model::InstanceKey(automation_id.to_string()),
        }),
        now,
    )?);
    Ok(Ok((
        statements,
        Answer::AutomationDisabled {
            automation_id: automation_id.clone(),
        },
    )))
}
