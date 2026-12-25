use crate::timing::FreshWakeCommand;
use central_storage::{ReadOutcome, Statement, StoreFailure};
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};
use fleet_runtime_ports::stored_values::string;
use fleet_runtime_ports::stored_values::{encode_json, format_utc_millis};
use fleet_runtime_ports::{
    guarded_statements::{exact, text},
    workspace_decode_error::corrupt,
};
use mail::{CentralMailAnswer as Answer, CentralMailRefusal as Refusal};
use workspace_ids::WakeId;
use workspace_model::{Timestamp, central_mail as mail};
/// Storage failures are outer errors and retained refusals are inner results.
/// The caller owns commit.
type WakePlan = Result<
    Result<(fleet_engine::DueWritePlan, mail::CentralMailAnswer), mail::CentralMailRefusal>,
    StoreFailure,
>;

pub fn plan_set_wake(
    command: FreshWakeCommand<'_>,
    mint: impl FnOnce() -> Result<WakeId, StoreFailure>,
) -> WakePlan {
    let due_at = command.due_at();
    let admitted_at = command.admitted_at();
    let at = || text(format_utc_millis(admitted_at));
    let id: WakeId = mint()?;
    let statements = vec![exact(
        "INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES (?,?,?,?,'active',?,?)",
        vec![
            text(&id),
            encode_json(command.target(), "mail JSON")?,
            text(format_utc_millis(due_at)),
            text(command.body().as_str()),
            at(),
            at(),
        ],
    )];
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(plan_due_table_change(
        &DueTableChange::PublishItem(DueOwnerTiming::at(
            DueItemKey {
                kind: DueKind::WakeTimer,
                subject: central_engine_model::InstanceKey(id.to_string()),
            },
            due_at,
        )?),
        admitted_at,
    )?);
    Ok(Ok((
        statements,
        Answer::WakeSet {
            wake_id: id,
            due_at,
        },
    )))
}

/// The legacy timer wake `CancelWake` names. An S4a wake shares the table but is never a
/// timer wake: it reads as absent here, so the legacy cancel answers `WakeNotFound`.
pub fn cancel_wake_read(wake_id: &WakeId) -> Statement {
    Statement {
        sql: "SELECT state FROM automation_wakes WHERE wake_id=? AND wake_kind <> 's4a'",
        args: vec![text(wake_id)],
    }
}

pub fn plan_cancel_wake(wake_id: &WakeId, now: Timestamp, rows: &ReadOutcome) -> WakePlan {
    let at = || text(format_utc_millis(now));
    let Some(row) = rows.rows.first() else {
        return Ok(Err(Refusal::WakeNotFound {
            wake_id: wake_id.clone(),
        }));
    };
    let state: mail::WakeState = serde_json::from_value(serde_json::Value::String(
        string(rows, row, "state")?.to_owned(),
    ))
    .map_err(|_| corrupt("automation_wakes.state"))?;
    if state == mail::WakeState::Done {
        return Ok(Err(Refusal::WakeAlreadyFired {
            wake_id: wake_id.clone(),
        }));
    }
    let mut statements = if state == mail::WakeState::Disabled {
        vec![]
    } else {
        vec![exact(
            "UPDATE automation_wakes SET state='disabled',updated_at=? WHERE wake_id=? AND state='active' AND wake_kind <> 's4a'",
            vec![at(), text(wake_id)],
        )]
    };
    statements.push(fleet_engine::plan_attempt_delete(
        &fleet_contracts::EngineSubject {
            kind: central_engine_model::MachineKind("wake_timer"),
            key: central_engine_model::InstanceKey(wake_id.to_string()),
        },
    ));
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(plan_due_table_change(
        &DueTableChange::RemoveItem(DueItemKey {
            kind: DueKind::WakeTimer,
            subject: central_engine_model::InstanceKey(wake_id.to_string()),
        }),
        now,
    )?);
    Ok(Ok((
        statements,
        Answer::WakeCancelled {
            wake_id: wake_id.clone(),
        },
    )))
}
