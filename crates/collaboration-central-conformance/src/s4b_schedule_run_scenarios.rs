#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Real engine dispatch, report and retry scenarios for both Central hosts.

use super::{
    ArmedAlarmFixture, AutomationId, Caller, CloseCode, CompetingApprovalFixture, DataFrame,
    Envelope, INSTRUCTION, LinkCallRefusal, LinkFrame, MacCall, MacCallKind, MacCallReply,
    MissedReason, ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, Result, ScheduleAnswer,
    ScheduleResult, ScheduleRunOutcome, ScheduleRunReportResult, ScheduleRunStateKind,
    StartAttempt, StartFailureReason, StartScheduleRun, StartScheduleRunReceipt, TypedCallResult,
    WebSocket, announce_mac_calls, call, create, heartbeat, json, next_due, receive_frame, renew,
    require_created, send_frame, utc,
};

use central_link_protocol::schedule_rpc::StartScheduleRunAdmission;

async fn start_at(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
    at: i64,
) -> Result<StartScheduleRun> {
    start_at_with_admission(fixture, socket, at, StartScheduleRunAdmission::Accepted).await
}

pub(super) async fn start_at_with_admission(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
    at: i64,
    admission: StartScheduleRunAdmission,
) -> Result<StartScheduleRun> {
    fixture
        .advance(u64::try_from(at - fixture.now_seconds())?)
        .await?;
    let receive = async {
        let (correlation_id, envelope) = offered_start(fixture, socket).await?;
        let start = envelope.body;
        send_frame(
            socket,
            LinkFrame::Data(DataFrame::MacCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Answered {
                    reply: MacCallReply::StartScheduleRun(Envelope {
                        target: envelope.target,
                        body: StartScheduleRunReceipt {
                            run_id: start.run_id.clone(),
                            attempt: start.attempt,
                            admission,
                        },
                    }),
                }),
            }),
        )
        .await?;
        Ok(start)
    };
    let ((), start) = futures_util::try_join!(fixture.observe_due_alarm(), receive)?;
    Ok(start)
}

async fn offered_start(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
) -> Result<(
    central_link_protocol::CorrelationId,
    Envelope<central_link_protocol::schedule_rpc::ScheduleRunTarget, StartScheduleRun>,
)> {
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("expected a typed Mac call".into());
    };
    let MacCall::StartScheduleRun(envelope) = *request else {
        return Err("expected StartScheduleRun".into());
    };
    let start = &envelope.body;
    let target = fixture.target()?;
    if envelope.target.organization_id != target.organization_id
        || !start.is_addressed_to(&envelope.target)
        || envelope.target.machine_id != target.machine_id
        || start.frozen_instruction.as_str() != INSTRUCTION
    {
        return Err("schedule start did not carry its exact target and frozen instruction".into());
    }
    Ok((correlation_id, envelope))
}

async fn start_socket(fixture: &impl ArmedAlarmFixture) -> Result<(WebSocket, Caller)> {
    let mut socket = fixture.connect_without_capabilities().await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::StartScheduleRun]).await?;
    let caller = Caller::register(fixture, &mut socket, "schedule-target").await?;
    heartbeat(&mut socket).await?;
    Ok((socket, caller))
}

async fn single_fire(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
    caller: &Caller,
    timeout: u32,
) -> Result<StartScheduleRun> {
    let due = next_due(fixture);
    let command = create(
        &caller.address,
        json!({"kind": "at", "at": utc(due)?}),
        "existingSession",
        timeout,
        0xb010,
    );
    let schedule = require_created(caller.command(socket, command).await?)?;
    let start = start_at(fixture, socket, due).await?;
    if start.schedule_id != *schedule.schedule_id()
        || start.due_at.timestamp() != due
        || start.session_id != caller.address.session_id
        || start.attempt != StartAttempt::AT_MARK
    {
        return Err(
            "the first start did not match its schedule, session, mark, and attempt".into(),
        );
    }
    Ok(start)
}

pub enum RunEnd {
    Finished,
    Failed,
    TimedOut,
}

pub async fn accepted_run_settles(
    fixture: &(impl ArmedAlarmFixture + CompetingApprovalFixture),
    ending: RunEnd,
) -> Result<()> {
    let (mut socket, caller) = start_socket(fixture).await?;
    let (_, mut other) = fixture.connect_competing_machine().await?;
    let start = single_fire(fixture, &mut socket, &caller, 1).await?;
    let acceptance = ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: utc(fixture.now_seconds())?,
    };
    let spoof = call::<ReportScheduleRunOutcomeRpc>(
        &mut other,
        &caller.organization,
        ReportScheduleRunOutcome {
            run_id: start.run_id.clone(),
            attempt: start.attempt,
            outcome: acceptance.clone(),
        },
    )
    .await?;
    if spoof
        != (TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted,
        })
    {
        return Err("another machine could report this run".into());
    }
    if caller
        .report(&mut socket, &start, acceptance.clone())
        .await?
        != (ScheduleRunReportResult::Recorded {})
        || caller.report(&mut socket, &start, acceptance).await?
            != (ScheduleRunReportResult::AlreadyRecorded {})
        || caller.run(&mut socket, &start.run_id).await?.state() != ScheduleRunStateKind::Running
    {
        return Err("acceptance did not enter Running and replay idempotently".into());
    }

    let expected = match ending {
        RunEnd::Finished => {
            if caller
                .report(&mut socket, &start, ScheduleRunOutcome::finished())
                .await?
                != (ScheduleRunReportResult::Recorded {})
            {
                return Err("run finish was not recorded".into());
            }
            ScheduleRunStateKind::Finished
        }
        RunEnd::Failed => {
            let reason = "fixture reported failure".to_owned().try_into()?;
            if caller
                .report(&mut socket, &start, ScheduleRunOutcome::failed(reason))
                .await?
                != (ScheduleRunReportResult::Recorded {})
            {
                return Err("run failure was not recorded".into());
            }
            ScheduleRunStateKind::Failed
        }
        RunEnd::TimedOut => {
            let alarm = fixture
                .armed_alarm_millis()
                .await?
                .ok_or("run timeout did not arm an alarm")?;
            let seconds = alarm.div_euclid(1000) - fixture.now_seconds();
            fixture.advance(u64::try_from(seconds)?).await?;
            fixture.observe_due_alarm().await?;
            ScheduleRunStateKind::TimedOut
        }
    };
    if caller.run(&mut socket, &start.run_id).await?.state() != expected {
        return Err("the run did not reach the expected terminal state".into());
    }
    other.close(CloseCode::Normal, None).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn rejected_start_retries_at_three_marks(fixture: &impl ArmedAlarmFixture) -> Result<()> {
    let (mut socket, caller) = start_socket(fixture).await?;
    let mut start = single_fire(fixture, &mut socket, &caller, 3600).await?;
    let due = start.due_at.timestamp();
    let run_id = start.run_id.clone();
    for attempt in 0..=3 {
        if start.run_id != run_id
            || start.attempt.get() != attempt
            || start.due_at.timestamp() != due
        {
            return Err("retry did not preserve the run and its original mark".into());
        }
        let outcome = ScheduleRunOutcome::StartFailed {
            reason: StartFailureReason::SessionBusy,
        };
        if caller.report(&mut socket, &start, outcome).await?
            != (ScheduleRunReportResult::Recorded {})
        {
            return Err("start refusal did not move the run".into());
        }
        if attempt < 3 {
            let next = due + i64::from(attempt + 1) * 300;
            if fixture.armed_alarm_millis().await? != Some(next * 1000) {
                return Err("retry did not arm the next five-minute mark".into());
            }
            renew(&mut socket, fixture.refresh().await?).await?;
            start = start_at(fixture, &mut socket, next).await?;
        }
    }
    let run = caller.run(&mut socket, &run_id).await?;
    if run.state() != ScheduleRunStateKind::Missed
        || run.missed_reason() != Some(MissedReason::SessionBusy)
    {
        return Err("the final rejected try did not settle as missed".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn offline_runs_retry_and_overlaps_page_back(
    fixture: &(impl ArmedAlarmFixture + CompetingApprovalFixture),
) -> Result<()> {
    let (mut socket, caller) = start_socket(fixture).await?;
    let (offline_machine, mut offline_socket) = fixture.connect_competing_machine().await?;
    let (offline, _) = crate::session_admission_scenarios::bind(
        &mut offline_socket,
        &offline_machine.organization_id,
        &offline_machine.machine_id,
        "offline-schedule-target",
    )
    .await?;
    offline_socket.close(CloseCode::Normal, None).await?;
    if fixture.now_seconds().rem_euclid(300) == 0 {
        fixture.advance(1).await?;
    }
    let schedule = require_created(
        caller
            .command(
                &mut socket,
                create(
                    &offline,
                    json!({"kind": "interval", "seconds": 300}),
                    "existingSession",
                    3600,
                    0xb020,
                ),
            )
            .await?,
    )?;
    let due = schedule
        .next_due_at()
        .ok_or("recurring schedule is not armed")?
        .timestamp();
    for mark in [due, due + 300, due + 600, due + 900] {
        if mark > due {
            renew(&mut socket, fixture.refresh().await?).await?;
        }
        fixture
            .advance(u64::try_from(mark - fixture.now_seconds())?)
            .await?;
        fixture.observe_due_alarm().await?;
    }
    let id: &AutomationId = schedule.schedule_id();
    let mut cursor = None;
    let mut saw_offline = false;
    let mut saw_overlap = false;
    for _ in 0..4 {
        let reply = caller
            .command(
                &mut socket,
                json!({"kind": "runsList", "scheduleId": id, "limit": 1, "afterRunId": cursor}),
            )
            .await?;
        let ScheduleResult::Answered(ScheduleAnswer::RunsListed {
            runs,
            next_after_run_id,
            ..
        }) = reply
        else {
            return Err("expected a run page".into());
        };
        let [run] = runs.as_slice() else {
            return Err("expected one run on the page".into());
        };
        if !cursor
            .as_ref()
            .is_none_or(|previous| run.run_id() < previous)
        {
            return Err("run page was not in descending ID order".into());
        }
        saw_offline |= run.missed_reason() == Some(MissedReason::MacOffline)
            && run.retry_count() == StartAttempt::LAST;
        saw_overlap |= run.missed_reason() == Some(MissedReason::PreviousRunStillRunning);
        cursor = next_after_run_id;
        if cursor.is_none() {
            break;
        }
    }
    if !saw_offline || !saw_overlap {
        return Err("offline retries and overlapping firings were not both recorded".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn overlapping_running_schedule_records_a_miss(
    fixture: &impl ArmedAlarmFixture,
) -> Result<()> {
    let (mut socket, caller) = start_socket(fixture).await?;
    if fixture.now_seconds().rem_euclid(300) == 0 {
        fixture.advance(1).await?;
    }
    let schedule = require_created(
        caller
            .command(
                &mut socket,
                create(
                    &caller.address,
                    json!({"kind": "interval", "seconds": 300}),
                    "existingSession",
                    3600,
                    0xb030,
                ),
            )
            .await?,
    )?;
    let due = schedule
        .next_due_at()
        .ok_or("recurring schedule is not armed")?
        .timestamp();
    let start = start_at(fixture, &mut socket, due).await?;
    let accepted_at = utc(fixture.now_seconds())?;
    if caller
        .report(
            &mut socket,
            &start,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at,
            },
        )
        .await?
        != (ScheduleRunReportResult::Recorded {})
    {
        return Err("the first turn was not accepted".into());
    }

    renew(&mut socket, fixture.refresh().await?).await?;
    fixture.advance(300).await?;
    // If the second occurrence incorrectly sends another start, reading it
    // fails the test before Central can wait on its unanswered receipt.
    use futures_util::future::{Either, select};
    use std::pin::pin;
    match select(
        pin!(fixture.observe_due_alarm()),
        pin!(receive_frame(&mut socket)),
    )
    .await
    {
        Either::Left((completed, _)) => completed?,
        Either::Right((frame, _)) => {
            return Err(format!("overlap should not send a Mac frame: {frame:?}").into());
        }
    }
    let reply = caller
        .command(
            &mut socket,
            json!({"kind": "runsList", "scheduleId": schedule.schedule_id()}),
        )
        .await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunsListed { runs, .. }) = reply else {
        return Err("expected two run records".into());
    };
    let [missed, running] = runs.as_slice() else {
        return Err("overlap did not write exactly one additional run".into());
    };
    if missed.missed_reason() != Some(MissedReason::PreviousRunStillRunning)
        || missed.due_at().timestamp() != due + 300
        || running.state() != ScheduleRunStateKind::Running
        || running.run_id() != &start.run_id
    {
        return Err("overlap changed the running turn or missed for the wrong reason".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// A one-shot schedule for the next mark, on the caller's own session.
async fn one_shot(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
    caller: &Caller,
) -> Result<(AutomationId, i64)> {
    let due = next_due(fixture);
    let command = create(
        &caller.address,
        json!({"kind":"at","at":utc(due)?}),
        "existingSession",
        900,
        0xb031,
    );
    let schedule = require_created(caller.command(socket, command).await?)?;
    Ok((schedule.schedule_id().clone(), due))
}

pub async fn lost_start_reply_reoffers_the_same_attempt(
    fixture: &impl ArmedAlarmFixture,
) -> Result<()> {
    let (mut socket, caller) = start_socket(fixture).await?;
    let (schedule, due) = one_shot(fixture, &mut socket, &caller).await?;
    let start = lost_reply_recovers(fixture, &mut socket, &caller, due).await?;
    if start.schedule_id != schedule
        || start.attempt != StartAttempt::AT_MARK
        || start.due_at.timestamp() != due
    {
        return Err("the recovered start is not the first try of its mark".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Owner, 7 September: "After machine downtime, catch up once for missed times." Central reaches
/// the mark twenty minutes late, before the Mac is back. The run waits for its next retry like
/// any other, starts there, and a lost reply is recovered.
pub async fn a_mark_reached_late_starts_once_its_mac_is_back(
    fixture: &impl ArmedAlarmFixture,
) -> Result<()> {
    let (mut socket, caller) = start_socket(fixture).await?;
    let (schedule, due) = one_shot(fixture, &mut socket, &caller).await?;
    socket.close(CloseCode::Normal, None).await?;

    let back = due + 20 * 60 + 20;
    fixture
        .advance(u64::try_from(back - fixture.now_seconds())?)
        .await?;
    fixture.observe_due_alarm().await?;
    let retry = due + 25 * 60;
    if fixture.armed_alarm_millis().await? != Some(retry * 1000) {
        return Err("a mark reached late did not arm the next five-minute retry".into());
    }

    let mut socket = fixture.connect_without_capabilities().await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::StartScheduleRun]).await?;
    heartbeat(&mut socket).await?;
    let start = lost_reply_recovers(fixture, &mut socket, &caller, retry).await?;
    if start.schedule_id != schedule || start.attempt.get() != 1 || start.due_at.timestamp() != due
    {
        return Err("the catch-up start is not the first retry of the missed mark".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// The start due at `at` is sent, its reply is lost, and the same try is offered again one
/// minute later and settles.
async fn lost_reply_recovers(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
    caller: &Caller,
    at: i64,
) -> Result<StartScheduleRun> {
    fixture
        .advance(u64::try_from(at - fixture.now_seconds())?)
        .await?;
    let withhold_reply = async {
        let (_, envelope) = offered_start(fixture, socket).await?;
        // The frame has been read, but Central gets no receipt before the five-second budget.
        fixture.advance(6).await?;
        Ok(envelope.body)
    };
    let ((), first) = futures_util::try_join!(fixture.observe_due_alarm(), withhold_reply)?;
    let awaiting = caller.run(socket, &first.run_id).await?;
    if awaiting.state() != ScheduleRunStateKind::Starting
        || fixture.armed_alarm_millis().await? != Some((at + 60) * 1000)
    {
        return Err("a lost receipt should leave the original start recoverable".into());
    }
    let recovered = start_at(fixture, socket, at + 60).await?;
    if recovered != first {
        return Err("recovery changed the run or the attempt on the wire".into());
    }
    for report in [
        ScheduleRunOutcome::TurnAccepted {
            run_session_id: None,
            accepted_at: utc(at)?,
        },
        ScheduleRunOutcome::finished(),
    ] {
        if caller.report(socket, &recovered, report).await?
            != (ScheduleRunReportResult::Recorded {})
        {
            return Err("Central did not settle the recovered attempt".into());
        }
    }
    if caller.run(socket, &first.run_id).await?.state() != ScheduleRunStateKind::Finished {
        return Err("the recovered run did not finish".into());
    }
    Ok(first)
}

pub async fn capacity_refusal_retries_on_next_mark(fixture: &impl ArmedAlarmFixture) -> Result<()> {
    use central_storage::{SqlValue, Statement};
    let (mut socket, caller) = start_socket(fixture).await?;
    let due = next_due(fixture);
    let schedule = require_created(
        caller
            .command(
                &mut socket,
                create(
                    &caller.address,
                    json!({"kind":"at","at":utc(due)?}),
                    "existingSession",
                    900,
                    0xb033,
                ),
            )
            .await?,
    )?;
    let start = start_at_with_admission(
        fixture,
        &mut socket,
        due,
        StartScheduleRunAdmission::CapacityFull,
    )
    .await?;
    let run = caller.run(&mut socket, &start.run_id).await?;
    if run.schedule_id() != schedule.schedule_id()
        || run.state() != ScheduleRunStateKind::Retrying
        || run.retry_count().get() != 1
        || fixture.armed_alarm_millis().await? != Some((due + 300) * 1000)
    {
        return Err("a typed capacity refusal did not schedule the five-minute retry".into());
    }
    let evidence = fixture.read(Statement {
        sql: "SELECT json_extract(state_json, '$.lastReason') FROM automation_schedule_runs WHERE run_id=?",
        args: vec![SqlValue::Text(start.run_id.as_str().to_owned())],
    }).await?;
    if evidence.rows != [vec![SqlValue::Text("sessionBusy".to_owned())]] {
        return Err("capacity did not record SessionBusy".into());
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

#[path = "s4b_schedule_socket_scenarios.rs"]
mod socket_scenarios;
pub use socket_scenarios::{ambiguous_schedule_sockets_retry, unique_schedule_socket_finishes};
