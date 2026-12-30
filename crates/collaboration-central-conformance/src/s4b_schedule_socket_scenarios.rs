#![forbid(unsafe_code)]
//! Coexisting physical carriers for one enrolled schedule target.

use super::{
    ArmedAlarmFixture, Caller, CloseCode, Result, ScheduleAnswer, ScheduleResult,
    ScheduleRunOutcome, ScheduleRunReportResult, ScheduleRunStateKind, WebSocket, create, json,
    next_due, receive_frame, require_created, single_fire, utc,
};
use central_storage::{SqlValue, Statement};

pub async fn unique_schedule_socket_finishes(
    fixture: &impl ArmedAlarmFixture,
    arrange: impl AsyncFnOnce(WebSocket) -> Result<[WebSocket; 2]>,
) -> Result<()> {
    // Registration itself requires a single current socket.
    let mut original = fixture.connect_without_capabilities().await?;
    let caller = Caller::register(fixture, &mut original, "schedule-target").await?;
    let [mut incapable, mut capable] = arrange(original).await?;
    let start = tokio::select! {
        result = single_fire(fixture, &mut capable, &caller, 900) => result?,
        _ = receive_frame(&mut incapable) => return Err("unexpected frame or close on incapable socket".into()),
    };
    for outcome in [
        ScheduleRunOutcome::TurnAccepted {
            run_session_id: None,
            accepted_at: utc(fixture.now_seconds())?,
        },
        ScheduleRunOutcome::finished(),
    ] {
        if caller.report(&mut capable, &start, outcome).await?
            != (ScheduleRunReportResult::Recorded {})
        {
            return Err("run report was not recorded on the sole capable socket".into());
        }
    }
    if caller.run(&mut capable, &start.run_id).await?.state() != ScheduleRunStateKind::Finished {
        return Err("the uniquely routed run did not finish".into());
    }
    incapable.close(CloseCode::Normal, None).await?;
    capable.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn ambiguous_schedule_sockets_retry(
    fixture: &impl ArmedAlarmFixture,
    add_peers: impl AsyncFnOnce() -> Result<[WebSocket; 2]>,
) -> Result<()> {
    let mut original = fixture.connect_without_capabilities().await?;
    let caller = Caller::register(fixture, &mut original, "schedule-target").await?;
    let [mut first, mut second] = add_peers().await?;
    let due = next_due(fixture);
    let command = create(
        &caller.address,
        json!({"kind":"at","at":utc(due)?}),
        "existingSession",
        900,
        0xb040,
    );
    let schedule = require_created(caller.command(&mut original, command).await?)?;
    fixture
        .advance(u64::try_from(due - fixture.now_seconds())?)
        .await?;
    tokio::select! {
        result = fixture.observe_due_alarm() => result?,
        _ = receive_frame(&mut original) => return Err("unexpected dispatch or close on original socket".into()),
        _ = receive_frame(&mut first) => return Err("unexpected dispatch or close on first peer".into()),
        _ = receive_frame(&mut second) => return Err("unexpected dispatch or close on second peer".into()),
    }
    let listed = caller
        .command(
            &mut original,
            json!({"kind":"runsList","scheduleId":schedule.schedule_id()}),
        )
        .await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunsListed { runs, .. }) = listed else {
        return Err("expected scheduled run history".into());
    };
    let [run] = runs.as_slice() else {
        return Err("expected a single recorded run".into());
    };
    if run.state() != ScheduleRunStateKind::Retrying
        || run.retry_count().get() != 1
        || run.schedule_id() != schedule.schedule_id()
        || run.due_at().timestamp() != due
    {
        return Err("ambiguous sockets did not defer the first offer".into());
    }
    let evidence = fixture.read(Statement {
        sql: "SELECT json_extract(state_json, '$.lastReason'),dispatched_machine_id FROM automation_schedule_runs WHERE run_id=?",
        args: vec![SqlValue::Text(run.run_id().as_str().to_owned())],
    }).await?;
    if evidence.rows
        != [vec![
            SqlValue::Text("macOffline".to_owned()),
            SqlValue::Null,
        ]]
    {
        return Err("expected MacOffline without a dispatched attachment".into());
    }
    first.close(CloseCode::Normal, None).await?;
    second.close(CloseCode::Normal, None).await?;
    original.close(CloseCode::Normal, None).await?;
    Ok(())
}
