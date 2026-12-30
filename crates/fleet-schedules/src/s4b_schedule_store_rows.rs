#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Strict codecs for the schedule and run owner rows.

use central_engine_model::{EngineTime, StateTag, supported_time};
use central_storage::StoreFailure;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use serde::{Serialize, de::DeserializeOwned};
use workspace_ids::{CentralSessionId, MachineId, SessionId, SessionRef};

use crate::{
    RunTimeoutSeconds, ScheduleCreator, ScheduleEnd, ScheduleRecord, ScheduleRunRecord,
    StartAttempt,
};

pub(crate) fn json(value: &impl Serialize, column: &str) -> Result<String, StoreFailure> {
    serde_json::to_string(value).map_err(|_| corrupt(column))
}

pub(crate) fn decode_json<T: DeserializeOwned>(
    value: &str,
    column: &str,
) -> Result<T, StoreFailure> {
    serde_json::from_str(value).map_err(|_| corrupt(column))
}

pub(crate) fn token(value: &impl Serialize, column: &str) -> Result<String, StoreFailure> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => Ok(word),
        Ok(_) | Err(_) => Err(corrupt(column)),
    }
}

fn from_token<T: DeserializeOwned>(value: String, column: &str) -> Result<T, StoreFailure> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|_| corrupt(column))
}

fn time(value: &str, column: &str) -> Result<EngineTime, StoreFailure> {
    let parsed = value.parse().map_err(|_| corrupt(column))?;
    if !supported_time(parsed) || format_utc_millis(parsed) != value {
        return Err(corrupt(column));
    }
    Ok(parsed)
}

fn required<'row>(value: Option<&'row str>, column: &str) -> Result<&'row str, StoreFailure> {
    value.ok_or_else(|| corrupt(column))
}

pub(crate) fn creator_key(creator: &ScheduleCreator) -> Result<String, StoreFailure> {
    json(creator, "created_by_key")
}

fn target(machine: String, session: String) -> Result<SessionRef, StoreFailure> {
    Ok(SessionRef {
        machine_id: MachineId::try_from(machine).map_err(|_| corrupt("target_machine_id"))?,
        session_id: SessionId::try_from(session).map_err(|_| corrupt("target_session_id"))?,
    })
}

fn timeout(seconds: i64) -> Result<RunTimeoutSeconds, StoreFailure> {
    u32::try_from(seconds)
        .ok()
        .and_then(|seconds| RunTimeoutSeconds::try_from(seconds).ok())
        .ok_or_else(|| corrupt("run_timeout_seconds"))
}

// The required timer-only expiry column carries the anchor for a schedule with no end.
// Only ends_at_json supplies the S4b end semantics.
pub(crate) fn stored_expiry(ends_at: ScheduleEnd, anchor: EngineTime) -> String {
    format_utc_millis(match ends_at {
        ScheduleEnd::None {} => anchor,
        ScheduleEnd::At { at } => at,
    })
}

pub(crate) struct StoredScheduleEntry {
    pub(crate) record: ScheduleRecord,
    pub(crate) target_central_session_id: Option<CentralSessionId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DispatchedRunAttachment {
    pub target: SessionRef,
    pub enrollment_id: Option<String>,
    pub attachment_generation: Option<i64>,
}

pub(crate) struct StoredRunEntry {
    pub(crate) record: ScheduleRunRecord,
    pub(crate) target_central_session_id: Option<CentralSessionId>,
    pub(crate) dispatched_attachment: Option<DispatchedRunAttachment>,
}

#[derive(sqlx::FromRow)]
pub(crate) struct StoredSchedule {
    catch_up_on_reconnect: i64,
    run_session_mode: String,
    fresh_launch_json: Option<String>,
    instruction_template_id: Option<String>,
    instruction_revision: Option<i64>,
    automation_id: String,
    target: String,
    target_machine_id: Option<String>,
    target_session_id: Option<String>,
    target_central_session_id: Option<String>,
    ownership: Option<String>,
    timing_rule: String,
    text: String,
    run_timeout_seconds: Option<i64>,
    state: String,
    created_by_json: Option<String>,
    created_by_key: Option<String>,
    created_at: String,
    anchor_at: String,
    next_due_at: Option<String>,
    evaluated_through_at: Option<String>,
    ends_at_json: Option<String>,
    expires_at: String,
    updated_at: String,
}

impl StoredSchedule {
    pub(crate) fn decode(self) -> Result<StoredScheduleEntry, StoreFailure> {
        let decoded_target = decode_json::<SessionRef>(&self.target, "target")?;
        if self.target_machine_id.as_deref() != Some(decoded_target.machine_id.as_str())
            || self.target_session_id.as_deref() != Some(decoded_target.session_id.as_str())
        {
            return Err(corrupt("target"));
        }
        let target_central_session_id = self
            .target_central_session_id
            .as_deref()
            .map(|value| {
                value
                    .parse::<CentralSessionId>()
                    .map_err(|_| corrupt("automation_schedules.target_central_session_id"))
            })
            .transpose()?;
        let creator = decode_json(
            required(self.created_by_json.as_deref(), "created_by_json")?,
            "created_by_json",
        )?;
        if self.created_by_key.as_deref() != Some(creator_key(&creator)?.as_str()) {
            return Err(corrupt("created_by_key"));
        }
        let anchor_at = time(&self.anchor_at, "anchor_at")?;
        let ends_at = decode_json(
            required(self.ends_at_json.as_deref(), "ends_at_json")?,
            "ends_at_json",
        )?;
        if stored_expiry(ends_at, anchor_at) != self.expires_at {
            return Err(corrupt("expires_at"));
        }
        use workspace_model::s4b_schedule_wire::RunSessionMode;
        let schedule = ScheduleRecord {
            catch_up_on_reconnect: match self.catch_up_on_reconnect {
                0 => false,
                1 => true,
                _ => return Err(corrupt("catch_up_on_reconnect")),
            },
            run_session_mode: match self.run_session_mode.as_str() {
                "existing_session" => RunSessionMode::ExistingSession,
                "own_thread" => RunSessionMode::OwnThread,
                "fresh_session_per_run" => RunSessionMode::FreshSessionPerRun,
                _ => return Err(corrupt("run_session_mode")),
            },
            fresh_launch: self
                .fresh_launch_json
                .as_deref()
                .map(|v| decode_json(v, "fresh_launch_json"))
                .transpose()?,
            instruction_template_id: self
                .instruction_template_id
                .map(|v| v.try_into().map_err(|_| corrupt("instruction_template_id")))
                .transpose()?,
            instruction_revision: self
                .instruction_revision
                .map(|v| v.try_into().map_err(|_| corrupt("instruction_revision")))
                .transpose()?,
            schedule_id: self
                .automation_id
                .try_into()
                .map_err(|_| corrupt("automation_id"))?,
            target: decoded_target,
            ownership: from_token(
                self.ownership.ok_or_else(|| corrupt("ownership"))?,
                "ownership",
            )?,
            timing: decode_json(&self.timing_rule, "timing_rule")?,
            instruction: self.text.try_into().map_err(|_| corrupt("text"))?,
            run_timeout: timeout(
                self.run_timeout_seconds
                    .ok_or_else(|| corrupt("run_timeout_seconds"))?,
            )?,
            state: from_token(self.state, "state")?,
            creator,
            created_at: time(&self.created_at, "created_at")?,
            anchor_at,
            next_due_at: self
                .next_due_at
                .as_deref()
                .map(|value| time(value, "next_due_at"))
                .transpose()?,
            evaluated_through_at: self
                .evaluated_through_at
                .as_deref()
                .map(|value| time(value, "evaluated_through_at"))
                .transpose()?,
            ends_at,
            updated_at: time(&self.updated_at, "updated_at")?,
        };
        schedule
            .check()
            .map_err(|_| corrupt("automation_schedules"))?;
        Ok(StoredScheduleEntry {
            record: schedule,
            target_central_session_id,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct StoredRun {
    #[sqlx(default)]
    run_session_id: Option<String>,
    #[sqlx(default)]
    run_summary: Option<String>,
    run_id: String,
    schedule_id: String,
    instruction_text: String,
    target_machine_id: String,
    target_session_id: String,
    target_central_session_id: Option<String>,
    dispatched_machine_id: Option<String>,
    dispatched_agent_session_id: Option<String>,
    dispatched_enrollment_id: Option<String>,
    dispatched_attachment_generation: Option<i64>,
    owner_machine: Option<String>,
    owner_session: Option<String>,
    effective_timeout_seconds: i64,
    due_at: String,
    retry_count: i64,
    state: String,
    state_json: String,
    created_at: String,
    updated_at: String,
}

impl StoredRun {
    pub(crate) fn decode(self) -> Result<StoredRunEntry, StoreFailure> {
        if self.owner_machine.as_deref() != Some(&self.target_machine_id)
            || self.owner_session.as_deref() != Some(&self.target_session_id)
        {
            return Err(corrupt("automation_schedule_runs.target"));
        }
        let target_central_session_id = self
            .target_central_session_id
            .as_deref()
            .map(|value| {
                value
                    .parse::<CentralSessionId>()
                    .map_err(|_| corrupt("automation_schedule_runs.target_central_session_id"))
            })
            .transpose()?;
        let dispatched_attachment = match (
            self.dispatched_machine_id,
            self.dispatched_agent_session_id,
            self.dispatched_enrollment_id,
            self.dispatched_attachment_generation,
        ) {
            (Some(machine), Some(session), Some(enrollment_id), Some(generation))
                if !enrollment_id.is_empty() && generation >= 1 =>
            {
                Some(DispatchedRunAttachment {
                    target: target(machine, session)?,
                    enrollment_id: Some(enrollment_id),
                    attachment_generation: Some(generation),
                })
            }
            (Some(machine), Some(session), None, None) => Some(DispatchedRunAttachment {
                target: target(machine, session)?,
                enrollment_id: None,
                attachment_generation: None,
            }),
            (None, None, None, None) => None,
            _ => {
                return Err(corrupt("automation_schedule_runs.dispatched_target"));
            }
        };
        let run = ScheduleRunRecord {
            run_session_id: self
                .run_session_id
                .map(|raw| raw.try_into().map_err(|_| corrupt("run_session_id")))
                .transpose()?,
            run_summary: self
                .run_summary
                .map(|raw| raw.try_into().map_err(|_| corrupt("run_summary")))
                .transpose()?,
            run_id: self.run_id.try_into().map_err(|_| corrupt("run_id"))?,
            schedule_id: self
                .schedule_id
                .try_into()
                .map_err(|_| corrupt("schedule_id"))?,
            instruction_text: self
                .instruction_text
                .try_into()
                .map_err(|_| corrupt("instruction_text"))?,
            target: target(self.target_machine_id, self.target_session_id)?,
            effective_timeout: timeout(self.effective_timeout_seconds)?,
            due_at: time(&self.due_at, "due_at")?,
            retry_count: u8::try_from(self.retry_count)
                .ok()
                .and_then(|attempt| StartAttempt::try_from(attempt).ok())
                .ok_or_else(|| corrupt("retry_count"))?,
            state: decode_json(&self.state_json, "state_json")?,
            created_at: time(&self.created_at, "created_at")?,
            updated_at: time(&self.updated_at, "updated_at")?,
        };
        if run.state_tag() != self.state {
            return Err(corrupt("state"));
        }
        run.check()
            .map_err(|_| corrupt("automation_schedule_runs"))?;
        Ok(StoredRunEntry {
            record: run,
            target_central_session_id,
            dispatched_attachment,
        })
    }
}
