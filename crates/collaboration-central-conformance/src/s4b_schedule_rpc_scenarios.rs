#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Shared schedule and run journeys over the Tokio and Workerd machine links.

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{announce_mac_calls, heartbeat, receive_frame, renew, send_frame},
    parent_approval_scenarios::CompetingApprovalFixture,
    s4a_wake_rpc_scenarios::ArmedAlarmFixture,
    session_link_scenarios::{answer, call, register_session},
};
use central_link_protocol::{
    DataFrame, LinkCallRefusal, LinkFrame, MacCall, MacCallKind, MacCallReply, TypedCallResult,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleCommandRpc,
        ScheduleRunOutcome, ScheduleRunReportResult, ScheduleSessionCall, StartScheduleRun,
        StartScheduleRunReceipt,
    },
};
use fleet_identity_protocol::{OrganizationId, SessionSecret};
use fleet_rpc::Envelope;
use reqwest_websocket::{CloseCode, WebSocket};
use serde_json::{Value, json};
use workspace_ids::{AutomationId, CentralSessionId, SessionRef};
use workspace_model::s4b_schedule_wire::{
    MissedReason, ScheduleAnswer, ScheduleErrorCode, ScheduleResult, ScheduleRunId,
    ScheduleRunStateKind, ScheduleRunSummaryView, StartAttempt, StartFailureReason,
};

const INSTRUCTION: &str = "instruction frozen when the schedule fires";

struct Caller {
    organization: OrganizationId,
    session_id: CentralSessionId,
    secret: SessionSecret,
    address: SessionRef,
}

impl Caller {
    async fn register(
        fixture: &impl ArmedAlarmFixture,
        socket: &mut WebSocket,
        name: &str,
    ) -> Result<Self> {
        let target = fixture.target()?;
        let (session_id, secret) = register_session(socket, &target.organization_id, name).await?;
        Ok(Self {
            organization: target.organization_id,
            session_id,
            secret,
            address: SessionRef {
                machine_id: target.machine_id,
                session_id: name.parse()?,
            },
        })
    }

    async fn command(&self, socket: &mut WebSocket, operation: Value) -> Result<ScheduleResult> {
        let result = call::<ScheduleCommandRpc>(
            socket,
            &self.organization,
            ScheduleSessionCall {
                session_id: self.session_id.clone(),
                secret: self.secret.clone(),
                input: serde_json::from_value(operation)?,
            },
        )
        .await?;
        Ok(answer::<ScheduleCommandRpc>(result, &self.organization)?.result)
    }

    async fn run(
        &self,
        socket: &mut WebSocket,
        run_id: &ScheduleRunId,
    ) -> Result<ScheduleRunSummaryView> {
        let result = self
            .command(socket, json!({"kind": "runShow", "runId": run_id}))
            .await?;
        match result {
            ScheduleResult::Answered(ScheduleAnswer::RunShown {
                run,
                frozen_instruction,
            }) if frozen_instruction.as_str() == INSTRUCTION => Ok(*run),
            other @ (ScheduleResult::Answered(_) | ScheduleResult::Failed(_)) => {
                Err(format!("run show did not return its frozen instruction: {other:?}").into())
            }
        }
    }

    async fn report(
        &self,
        socket: &mut WebSocket,
        start: &StartScheduleRun,
        outcome: ScheduleRunOutcome,
    ) -> Result<ScheduleRunReportResult> {
        let expected = outcome.kind();
        let result = call::<ReportScheduleRunOutcomeRpc>(
            socket,
            &self.organization,
            ReportScheduleRunOutcome {
                run_id: start.run_id.clone(),
                attempt: start.attempt,
                outcome,
            },
        )
        .await?;
        let reply = answer::<ReportScheduleRunOutcomeRpc>(result, &self.organization)?;
        if reply.run_id != start.run_id
            || reply.attempt != start.attempt
            || reply.report_kind != expected
        {
            return Err("Central echoed the wrong report".into());
        }
        Ok(reply.result)
    }
}

fn operation_id(suffix: u16) -> String {
    format!("019f0000-0000-7000-8000-00000000{suffix:04x}")
}

fn utc(seconds: i64) -> Result<workspace_model::Timestamp> {
    workspace_model::Timestamp::from_timestamp(seconds, 0).ok_or_else(|| "fixture UTC".into())
}

fn next_due(fixture: &impl ArmedAlarmFixture) -> i64 {
    let now = fixture.now_seconds();
    (now.div_euclid(300) + if now.rem_euclid(300) >= 250 { 2 } else { 1 }) * 300
}

fn create(target: &SessionRef, timing: Value, ownership: &str, timeout: u32, id: u16) -> Value {
    json!({
        "kind": "create", "operationId": operation_id(id), "target": target,
        "threadOwnership": ownership, "timing": timing, "endsAt": {"kind": "none"},
        "instruction": INSTRUCTION, "runTimeoutSeconds": timeout,
    })
}

fn require_created(
    result: ScheduleResult,
) -> Result<workspace_model::s4b_schedule_wire::ScheduleSummaryView> {
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) = result else {
        return Err(format!("expected a created schedule: {result:?}").into());
    };
    Ok(*schedule)
}

fn require_failure(result: ScheduleResult, code: ScheduleErrorCode) -> Result<()> {
    if matches!(&result, ScheduleResult::Failed(error) if error.code == code) {
        Ok(())
    } else {
        Err(format!("expected {code:?}: {result:?}").into())
    }
}

pub async fn schedule_commands_respect_proof_visibility_and_pages(
    fixture: &impl ArmedAlarmFixture,
) -> Result<()> {
    let mut socket = fixture.connect_without_capabilities().await?;
    let caller = Caller::register(fixture, &mut socket, "schedule-creator").await?;
    let other = Caller::register(fixture, &mut socket, "unrelated-session").await?;
    let due = next_due(fixture);
    let timing = json!({"kind": "at", "at": utc(due)?});
    let command = create(
        &caller.address,
        timing.clone(),
        "existingSession",
        3600,
        0xb001,
    );
    let first = require_created(caller.command(&mut socket, command.clone()).await?)?;
    let id = first.schedule_id();
    fixture.drop_armed_alarm().await?;
    let rejected = call::<ScheduleCommandRpc>(
        &mut socket,
        &caller.organization,
        ScheduleSessionCall {
            session_id: caller.session_id.clone(),
            secret: SessionSecret::from_bytes(&[0x5a; 32]),
            input: serde_json::from_value(create(
                &caller.address,
                timing.clone(),
                "existingSession",
                3600,
                0xb002,
            ))?,
        },
    )
    .await?;
    if rejected
        != (TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        })
    {
        return Err("a forged schedule write was admitted".into());
    }
    let shown = caller
        .command(&mut socket, json!({"kind": "show", "scheduleId": id}))
        .await?;
    if !matches!(shown, ScheduleResult::Answered(ScheduleAnswer::Shown { schedule, instruction })
        if schedule.as_ref() == &first && instruction.as_str() == INSTRUCTION)
        || fixture.armed_alarm_millis().await?.is_some()
    {
        return Err(
            "schedule show did not return the record or a read/refusal published an alarm".into(),
        );
    }
    let repeated = require_created(caller.command(&mut socket, command).await?)?;
    if repeated != first || fixture.armed_alarm_millis().await? != Some(due * 1000) {
        return Err("schedule replay did not preserve its receipt and publish the alarm".into());
    }
    let changed_request = create(
        &caller.address,
        timing.clone(),
        "existingSession",
        3601,
        0xb001,
    );
    require_failure(
        caller.command(&mut socket, changed_request).await?,
        ScheduleErrorCode::OperationIdReused,
    )?;

    let second = require_created(
        caller
            .command(
                &mut socket,
                create(
                    &caller.address,
                    timing.clone(),
                    "existingSession",
                    3600,
                    0xb003,
                ),
            )
            .await?,
    )?;
    let listed = caller
        .command(&mut socket, json!({"kind": "list", "limit": 1}))
        .await?;
    let ScheduleResult::Answered(ScheduleAnswer::Listed {
        schedules,
        next_after_schedule_id: Some(cursor),
        ..
    }) = listed
    else {
        return Err("expected a schedule page with continuation".into());
    };
    if schedules != [first.clone()] || &cursor != id || second.schedule_id() <= id {
        return Err("first page did not use ascending schedule IDs".into());
    }
    let listed = caller
        .command(
            &mut socket,
            json!({"kind": "list", "limit": 1, "afterScheduleId": cursor}),
        )
        .await?;
    if !matches!(listed, ScheduleResult::Answered(ScheduleAnswer::Listed { schedules, next_after_schedule_id: None, .. }) if schedules == [second])
    {
        return Err("schedule continuation lost or revisited a row".into());
    }
    require_failure(
        other
            .command(&mut socket, json!({"kind": "show", "scheduleId": id}))
            .await?,
        ScheduleErrorCode::ScheduleNotFound,
    )?;
    require_failure(
        other
            .command(
                &mut socket,
                json!({"kind": "disable", "scheduleId": id, "operationId": operation_id(0xb004)}),
            )
            .await?,
        ScheduleErrorCode::UnauthorizedActor,
    )?;
    let updated = caller.command(&mut socket, json!({"kind": "updateInstruction", "scheduleId": id, "operationId": operation_id(0xb005), "instruction": "new instruction"})).await?;
    if !matches!(
        updated,
        ScheduleResult::Answered(ScheduleAnswer::InstructionUpdated { .. })
    ) {
        return Err("schedule instruction was not updated".into());
    }
    let updated = caller.command(&mut socket, json!({"kind": "updateTimeout", "scheduleId": id, "operationId": operation_id(0xb006), "runTimeoutSeconds": 42})).await?;
    if !matches!(updated, ScheduleResult::Answered(ScheduleAnswer::TimeoutUpdated { schedule, .. }) if schedule.run_timeout_seconds().seconds() == 42)
    {
        return Err("schedule timeout was not updated".into());
    }
    let owned_thread = Caller::register(fixture, &mut socket, "owned-thread")
        .await?
        .address;
    let owned = require_created(
        caller
            .command(
                &mut socket,
                create(&owned_thread, timing.clone(), "ownThread", 3600, 0xb007),
            )
            .await?,
    )?;
    let owned_id = owned.schedule_id();
    let disabled = caller
        .command(
            &mut socket,
            json!({"kind": "disable", "scheduleId": owned_id, "operationId": operation_id(0xb008)}),
        )
        .await?;
    if !matches!(
        disabled,
        ScheduleResult::Answered(ScheduleAnswer::Disabled { .. })
    ) {
        return Err("schedule was not disabled".into());
    }
    require_failure(
        caller
            .command(
                &mut socket,
                create(
                    &owned_thread,
                    timing.clone(),
                    "existingSession",
                    3600,
                    0xb009,
                ),
            )
            .await?,
        ScheduleErrorCode::ThreadOwnedByAnotherSchedule,
    )?;
    require_failure(
        caller
            .command(
                &mut socket,
                create(&caller.address, timing, "ownThread", 3600, 0xb00a),
            )
            .await?,
        ScheduleErrorCode::ThreadAlreadyScheduled,
    )?;
    let enabled = caller
        .command(
            &mut socket,
            json!({"kind": "enable", "scheduleId": owned_id, "operationId": operation_id(0xb00b)}),
        )
        .await?;
    if !matches!(
        enabled,
        ScheduleResult::Answered(ScheduleAnswer::Enabled { .. })
    ) {
        return Err("schedule was not enabled".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

#[path = "s4b_schedule_run_scenarios.rs"]
mod run_scenarios;
pub use run_scenarios::{
    RunEnd, a_mark_reached_late_starts_once_its_mac_is_back, accepted_run_settles,
    ambiguous_schedule_sockets_retry, capacity_refusal_retries_on_next_mark,
    lost_start_reply_reoffers_the_same_attempt, offline_runs_retry_and_overlaps_page_back,
    overlapping_running_schedule_records_a_miss, rejected_start_retries_at_three_marks,
    unique_schedule_socket_finishes,
};

#[path = "schedules/s4b_fresh_grant_scenarios.rs"]
mod fresh_grants;
pub use fresh_grants::fresh_session_grants;

pub async fn damaged_reconnect_candidate(fixture: &impl ArmedAlarmFixture) -> Result<()> {
    use central_storage::{SqlValue::Text, Statement};
    let mut socket = fixture.connect_without_capabilities().await?;
    let caller = Caller::register(fixture, &mut socket, "reconnect-target").await?;
    if fixture.now_seconds().rem_euclid(300) == 0 {
        fixture.advance(1).await?;
    }
    let mut schedules = Vec::new();
    for operation in [0xb051, 0xb052] {
        let mut request = create(
            &caller.address,
            json!({"kind":"interval","seconds":3600}),
            "existingSession",
            900,
            operation,
        );
        request
            .as_object_mut()
            .ok_or("expected schedule creation object")?
            .insert("catchUpOnReconnect".into(), json!(true));
        schedules.push(require_created(
            caller.command(&mut socket, request).await?,
        )?);
    }
    socket.close(CloseCode::Normal, None).await?;
    schedules.sort_by_key(|s| s.schedule_id().clone());
    let [first, second] = schedules.as_slice() else {
        return Err("expected two catch-up schedules".into());
    };
    let due = first.next_due_at().ok_or("missing due mark")?.timestamp();
    for mark in [due, due + 300, due + 600, due + 900] {
        fixture
            .advance(u64::try_from(mark - fixture.now_seconds())?)
            .await?;
        fixture.observe_due_alarm().await?;
    }
    let damaged = Text(first.schedule_id().as_str().to_owned());
    let healthy = Text(second.schedule_id().as_str().to_owned());
    let both = vec![damaged.clone(), healthy.clone()];
    let prior = fixture
        .read(Statement {
            sql: "SELECT schedule_id,state,json_extract(state_json,'$.reason')
              FROM automation_schedule_runs WHERE schedule_id IN (?,?) ORDER BY schedule_id",
            args: both.clone(),
        })
        .await?;
    let missed = |id| vec![id, Text("missed".into()), Text("macOffline".into())];
    assert_eq!(
        prior.rows,
        [missed(damaged.clone()), missed(healthy.clone())]
    );
    fixture
        .fixture_write(Statement {
            sql: "UPDATE automation_schedule_runs SET state_json='{}' WHERE schedule_id=?",
            args: vec![damaged.clone()],
        })
        .await?;

    let mut socket = fixture.connect_without_capabilities().await?;
    heartbeat(&mut socket).await?;
    let runs = fixture
        .read(Statement {
            sql: "SELECT schedule_id,state FROM automation_schedule_runs
              WHERE schedule_id IN (?,?) ORDER BY schedule_id,state",
            args: both,
        })
        .await?;
    assert_eq!(
        runs.rows,
        [
            vec![damaged, Text("missed".into())],
            vec![healthy.clone(), Text("due".into())],
            vec![healthy, Text("missed".into())]
        ]
    );
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
