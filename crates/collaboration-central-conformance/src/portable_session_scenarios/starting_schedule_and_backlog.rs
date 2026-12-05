//! Dual-host conformance proofs for:
//! 1. C3: `Starting` schedule attempt recovery attachment fencing (moved session
//!    and ABA same-physical-tuple higher-generation return do NOT redispatch a
//!    duplicate `StartScheduleRun`; run stays `Starting` then settles to
//!    `StartUnconfirmed` at takeup deadline while new occurrences succeed).
//! 2. C4: >100 queued messages (125) targeting `S` stream to already-connected
//!    `B` on `ReattachSession` without reconnecting `B` or sending any unrelated
//!    call on `B`, with exact original eligible IDs and zero lost/duplicate
//!    deliveries.
use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, DataFrame, LinkFrame, MacCall, MacCallKind, MacCallReply,
    TypedCallResult,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleCommandRpc,
        ScheduleRunOutcome, ScheduleRunReportResult, ScheduleSessionCall, StartScheduleRun,
        StartScheduleRunAdmission, StartScheduleRunReceipt,
    },
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};
use workspace_ids::SessionRef;
use workspace_model::s4b_schedule_wire::{
    ScheduleAnswer, ScheduleResult, ScheduleRunId, ScheduleRunStateKind, ScheduleSummaryView,
};

pub use super::large_backlog_move::run_large_backlog_reattach_on_already_connected_b;
use super::{
    BoundSession, MACHINE_B, MachineHandle, PortableSessionFixture, advance_keeping_links_alive,
    assert_no_pending_frames, call_central, connect_ready_machine, install_owner_and_member_floors,
    owner_with_fresh_2fa, reattach_and_bind_capturing, register_ordinary, send_machine_frame, text,
    utc, uuid_key,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

const FIVE_MINUTES: i64 = 300;

fn next_five_minute_mark(now_seconds: i64) -> i64 {
    let look_ahead = central_engine_model::DueBatchPolicy::DEFAULT
        .look_ahead
        .num_seconds();
    let mut due = (now_seconds.div_euclid(FIVE_MINUTES) + 1) * FIVE_MINUTES;
    if due - now_seconds <= look_ahead {
        due += FIVE_MINUTES;
    }
    due
}

async fn open_fresh_owner(
    fixture: &impl PortableSessionFixture,
    org: &OrganizationId,
) -> Result<WebSocket> {
    fixture
        .connect_person(&owner_with_fresh_2fa(org, fixture.now_seconds())?, 300, 600)
        .await
}

async fn schedule_command(
    socket: &mut WebSocket,
    org: &OrganizationId,
    session: &BoundSession,
    operation: Value,
    key: u32,
) -> Result<ScheduleResult> {
    let input = serde_json::from_value(operation)?;
    let raw = call_central::<ScheduleCommandRpc>(
        socket,
        org.clone(),
        ScheduleSessionCall {
            session_id: session.central_session_id.clone(),
            secret: session.secret.clone(),
            input,
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered schedule reply, got {raw:?}").into());
    };
    let Some(envelope) = ScheduleCommandRpc::take_reply(reply) else {
        return Err("unexpected schedule reply variant".into());
    };
    Ok(envelope.body.result)
}

async fn report_schedule_outcome(
    socket: &mut WebSocket,
    org: &OrganizationId,
    start: &StartScheduleRun,
    outcome: ScheduleRunOutcome,
    key: u32,
) -> Result<ScheduleRunReportResult> {
    let raw = call_central::<ReportScheduleRunOutcomeRpc>(
        socket,
        org.clone(),
        ReportScheduleRunOutcome {
            run_id: start.run_id.clone(),
            attempt: start.attempt,
            outcome,
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered schedule report, got {raw:?}").into());
    };
    let Some(envelope) = ReportScheduleRunOutcomeRpc::take_reply(reply) else {
        return Err("unexpected schedule report variant".into());
    };
    Ok(envelope.body.result)
}

fn create_schedule_json(target: &SessionRef, due: i64, op_key: u32) -> Result<Value> {
    Ok(json!({
        "kind": "create",
        "operationId": uuid_key(op_key),
        "target": target,
        "threadOwnership": "existingSession",
        "timing": {"kind": "at", "at": utc(due)?},
        "endsAt": {"kind": "none"},
        "instruction": "starting recovery fence test",
        "runTimeoutSeconds": 3600,
    }))
}

async fn receive_schedule_start(
    socket: &mut WebSocket,
    expected_org: &OrganizationId,
    expected_machine: &MachineHandle,
    expected_session: &BoundSession,
    expected_schedule: &ScheduleSummaryView,
) -> Result<(
    central_link_protocol::CorrelationId,
    Envelope<central_link_protocol::schedule_rpc::ScheduleRunTarget, StartScheduleRun>,
)> {
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("expected CallMac::StartScheduleRun on destination socket".into());
    };
    let MacCall::StartScheduleRun(envelope) = *request else {
        return Err(format!("expected StartScheduleRun, got {request:?}").into());
    };
    let start = &envelope.body;
    if &envelope.target.organization_id != expected_org
        || envelope.target.machine_id != expected_machine.machine_id
        || start.schedule_id != *expected_schedule.schedule_id()
        || start.session_id != expected_session.address.session_id
    {
        return Err(format!(
            "StartScheduleRun targeted wrong destination: target={:?}, start={start:?}",
            envelope.target
        )
        .into());
    }
    Ok((correlation_id, envelope))
}

async fn reply_schedule_start(
    socket: &mut WebSocket,
    correlation_id: central_link_protocol::CorrelationId,
    envelope: Envelope<central_link_protocol::schedule_rpc::ScheduleRunTarget, StartScheduleRun>,
    admission: StartScheduleRunAdmission,
) -> Result<StartScheduleRun> {
    let start = envelope.body;
    send_machine_frame(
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
}

async fn accept_schedule_start(
    socket: &mut WebSocket,
    expected_org: &OrganizationId,
    expected_machine: &MachineHandle,
    expected_session: &BoundSession,
    expected_schedule: &ScheduleSummaryView,
) -> Result<StartScheduleRun> {
    let (correlation_id, envelope) = receive_schedule_start(
        socket,
        expected_org,
        expected_machine,
        expected_session,
        expected_schedule,
    )
    .await?;
    reply_schedule_start(
        socket,
        correlation_id,
        envelope,
        StartScheduleRunAdmission::Accepted,
    )
    .await
}

async fn assert_run_dispatched_attachment(
    fixture: &impl PortableSessionFixture,
    run_id: &ScheduleRunId,
    expected_state: &str,
    machine: &MachineHandle,
    generation: u64,
) -> Result<()> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT state, dispatched_machine_id, dispatched_enrollment_id, dispatched_attachment_generation FROM automation_schedule_runs WHERE run_id=?",
            args: vec![text(run_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        rows,
        vec![vec![
            text(expected_state),
            text(machine.machine_id.as_str()),
            text(machine.enrollment_id.as_str()),
            SqlValue::Integer(i64::try_from(generation)?.try_into()?),
        ]]
    );
    Ok(())
}

/// Drives recovery alarms across the takeup window, asserting zero duplicate
/// starts on both sockets during intermediate recoveries and `StartUnconfirmed`
/// once the takeup deadline (`due + 15m50s`) passes.
async fn verify_fenced_starting_settles_unconfirmed(
    fixture: &impl PortableSessionFixture,
    due: i64,
    run_id: &ScheduleRunId,
    machine_a: &MachineHandle,
    sock_a: &mut WebSocket,
    machine_b: &MachineHandle,
    sock_b: &mut WebSocket,
) -> Result<()> {
    for mark in [due + 61, due + 481, due + 901] {
        advance_keeping_links_alive(
            fixture,
            mark,
            &mut [(machine_a, sock_a), (machine_b, sock_b)],
        )
        .await?;
        fixture.observe_due_alarm().await?;
        assert_no_pending_frames(sock_a).await?;
        assert_no_pending_frames(sock_b).await?;
        let state_rows = fixture
            .read(Statement {
                sql: "SELECT state FROM automation_schedule_runs WHERE run_id=?",
                args: vec![text(run_id.as_str())],
            })
            .await?
            .rows;
        assert_eq!(state_rows, vec![vec![text("starting")]]);
    }
    advance_keeping_links_alive(
        fixture,
        due + 956,
        &mut [(machine_a, sock_a), (machine_b, sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    assert_no_pending_frames(sock_a).await?;
    assert_no_pending_frames(sock_b).await?;
    let settled_rows = fixture
        .read(Statement {
            sql: "SELECT state FROM automation_schedule_runs WHERE run_id=?",
            args: vec![text(run_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(settled_rows, vec![vec![text("start_unconfirmed")]]);
    Ok(())
}

pub async fn run_starting_schedule_recovery_fencing(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd501), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    let mut sock_a =
        connect_ready_machine(fixture, &machine_a, &[MacCallKind::StartScheduleRun]).await?;
    let mut sock_b =
        connect_ready_machine(fixture, &machine_b, &[MacCallKind::StartScheduleRun]).await?;
    let s_g1 = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "starting-s", 0xd510).await?;

    // --- 0. Hold AFTER due commit BEFORE first socket write (`beforeScheduleStartWrite`) ---
    // Move S: A(g1) -> B(g2) while S0's initial wire send is held; first-write turn MUST
    // fence before writing any bytes to A -> ZERO start on A, run transitions to Retrying
    // (definitely not sent), and legitimate next retry mark dispatches to current B(g2)!
    let due0 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s0, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g1,
        create_schedule_json(&s_g1.address, due0, 0xd506)?,
        0xd508,
    )
    .await?
    else {
        return Err("expected S0 Created".into());
    };
    let s0 = *s0;
    fixture.hold_central("beforeScheduleStartWrite").await?;
    advance_keeping_links_alive(
        fixture,
        due0,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let s_g2_pre = {
        let alarm_fut = fixture.observe_due_alarm();
        let held_fut = fixture.until_held_central("beforeScheduleStartWrite");
        tokio::pin!(alarm_fut);
        tokio::pin!(held_fut);
        let s_g2_pre = tokio::select! {
            early = &mut alarm_fut => {
                return Err(format!("S0 due alarm finished before BeforeScheduleStartWrite: {early:?}").into());
            }
            held = &mut held_fut => {
                held?;
                let (moved, _) = reattach_and_bind_capturing(
                    fixture,
                    &mut owner_sock,
                    &mut sock_b,
                    &s_g1,
                    &machine_b,
                    "starting-b-pre",
                    0xd50a,
                )
                .await?;
                fixture.release_central("beforeScheduleStartWrite").await?;
                moved
            }
        };
        alarm_fut.await?;
        s_g2_pre
    };
    assert_no_pending_frames(&mut sock_a).await?;
    assert_no_pending_frames(&mut sock_b).await?;
    // S0 was definitely not sent to A -> settled to Retrying (no false Running), then legitimately runs on B at due0 + 5m!
    let s0_state = fixture
        .read(Statement {
            sql: "SELECT state FROM automation_schedule_runs WHERE schedule_id=?",
            args: vec![text(s0.schedule_id().as_str())],
        })
        .await?
        .rows;
    assert_eq!(s0_state, vec![vec![text("retrying")]]);
    advance_keeping_links_alive(
        fixture,
        due0 + FIVE_MINUTES,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_0) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_b, &org, &machine_b, &s_g2_pre, &s0)
    )?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_0,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd50c,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_0,
            ScheduleRunOutcome::TurnFinished {},
            0xd50e,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );

    // Move back to A(g3) for the already-sent Starting acceptance & recovery fence tests.
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g3_start, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g2_pre,
        &machine_a,
        "starting-s",
        0xd50f,
    )
    .await?;
    assert_eq!(
        s_g3_start.generation,
        AttachmentGeneration::try_from(3_u64)?
    );

    // --- 1. Unconfirmed Starting attempt on A(g3) moved to B(g4): delayed TurnAccepted refused + zero start on B -> StartUnconfirmed ---
    let due1 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s1, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g3_start,
        create_schedule_json(&s_g3_start.address, due1, 0xd512)?,
        0xd514,
    )
    .await?
    else {
        return Err("expected S1 Created".into());
    };
    let s1 = *s1;
    advance_keeping_links_alive(
        fixture,
        due1,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    // A accepts the RPC delivery offer, leaving the run in `Starting` (withholding TurnAccepted).
    let ((), start_1) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g3_start, &s1)
    )?;
    assert_run_dispatched_attachment(fixture, &start_1.run_id, "starting", &machine_a, 3).await?;

    // Move S: A(g3) -> B(g4) while S1's run is still Starting!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g4_b, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g3_start,
        &machine_b,
        "starting-b-4",
        0xd516,
    )
    .await?;
    // Delayed TurnAccepted from retired A(g3) AFTER move MUST be refused with StaleAttempt (no false Running)!
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_1,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd518,
        )
        .await?,
        ScheduleRunReportResult::StaleAttempt {}
    );
    assert_run_dispatched_attachment(fixture, &start_1.run_id, "starting", &machine_a, 3).await?;
    verify_fenced_starting_settles_unconfirmed(
        fixture,
        due1,
        &start_1.run_id,
        &machine_a,
        &mut sock_a,
        &machine_b,
        &mut sock_b,
    )
    .await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_1, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g4_b,
        json!({"kind": "runShow", "runId": start_1.run_id}),
        0xd51c,
    )
    .await?
    else {
        return Err("expected B(g4) runShow for S1".into());
    };
    assert_eq!(run_1.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 2. ABA same physical tuple (machine_a, enrollment_a, "starting-s") at g5 -> g6 -> g7 ---
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g5_a, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g4_b,
        &machine_a,
        "starting-s",
        0xd520,
    )
    .await?;
    assert_eq!(s_g5_a.generation, AttachmentGeneration::try_from(5_u64)?);

    let due2 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s2, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g5_a,
        create_schedule_json(&s_g5_a.address, due2, 0xd524)?,
        0xd526,
    )
    .await?
    else {
        return Err("expected S2 Created".into());
    };
    let s2 = *s2;
    advance_keeping_links_alive(
        fixture,
        due2,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_2) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g5_a, &s2)
    )?;
    assert_run_dispatched_attachment(fixture, &start_2.run_id, "starting", &machine_a, 5).await?;

    // Bounce A(g5) -> B(g6) -> A(g7) back to the EXACT same (machine_a, enrollment_a, "starting-s")!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g6_b, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g5_a,
        &machine_b,
        "starting-b-6",
        0xd528,
    )
    .await?;
    let (s_g7_a, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g6_b,
        &machine_a,
        "starting-s",
        0xd52c,
    )
    .await?;
    assert_eq!(s_g7_a.generation, AttachmentGeneration::try_from(7_u64)?);

    // Delayed ABA TurnAccepted from the exact same physical tuple at g7 != dispatched g5 MUST be refused!
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_2,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd52e,
        )
        .await?,
        ScheduleRunReportResult::StaleAttempt {}
    );
    assert_run_dispatched_attachment(fixture, &start_2.run_id, "starting", &machine_a, 5).await?;

    // Same physical tuple at g7 != dispatched g5 MUST NOT redispatch a duplicate start!
    verify_fenced_starting_settles_unconfirmed(
        fixture,
        due2,
        &start_2.run_id,
        &machine_a,
        &mut sock_a,
        &machine_b,
        &mut sock_b,
    )
    .await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_2, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g7_a,
        json!({"kind": "runShow", "runId": start_2.run_id}),
        0xd530,
    )
    .await?
    else {
        return Err("expected A(g7) runShow for S2".into());
    };
    assert_eq!(run_2.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 3. Positive control: fresh occurrence on A(g7) accepted -> Running -> move -> idempotent replay + original holder finishes ---
    let due3 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s3, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g7_a,
        create_schedule_json(&s_g7_a.address, due3, 0xd534)?,
        0xd536,
    )
    .await?
    else {
        return Err("expected S3 Created".into());
    };
    let s3 = *s3;
    advance_keeping_links_alive(
        fixture,
        due3,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_3) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g7_a, &s3)
    )?;
    assert_run_dispatched_attachment(fixture, &start_3.run_id, "starting", &machine_a, 7).await?;
    let accepted_3_at = utc(fixture.now_seconds())?;
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: accepted_3_at,
            },
            0xd538,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    // Move S: A(g7) -> B(g8) AFTER Running was already recorded!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g8_b, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g7_a,
        &machine_b,
        "starting-b-8",
        0xd539,
    )
    .await?;
    // Original holder A's idempotent replay of TurnAccepted returns AlreadyRecorded, and TurnFinished succeeds!
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: accepted_3_at,
            },
            0xd53b,
        )
        .await?,
        ScheduleRunReportResult::AlreadyRecorded {}
    );
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::TurnFinished {},
            0xd53a,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_3, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g8_b,
        json!({"kind": "runShow", "runId": start_3.run_id}),
        0xd53c,
    )
    .await?
    else {
        return Err("expected B(g8) runShow for S3".into());
    };
    assert_eq!(run_3.state(), ScheduleRunStateKind::Finished);

    // --- 4. Held recovery CapacityFull across move A(g9) -> B(g10): stays Starting, zero second start on B, settles to StartUnconfirmed ---
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g9_a, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g8_b,
        &machine_a,
        "starting-s",
        0xd540,
    )
    .await?;
    assert_eq!(s_g9_a.generation, AttachmentGeneration::try_from(9_u64)?);

    let due4 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s4, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g9_a,
        create_schedule_json(&s_g9_a.address, due4, 0xd542)?,
        0xd544,
    )
    .await?
    else {
        return Err("expected S4 Created".into());
    };
    let s4 = *s4;
    advance_keeping_links_alive(
        fixture,
        due4,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_4) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g9_a, &s4)
    )?;
    assert_run_dispatched_attachment(fixture, &start_4.run_id, "starting", &machine_a, 9).await?;

    // Advance to the recovery mark so a recovery StartScheduleRun crosses A(g9)'s socket,
    // hold A's CapacityFull reply across a committed move A(g9) -> B(g10), then release it.
    advance_keeping_links_alive(
        fixture,
        due4 + 61,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let s_g10_b = {
        let alarm_fut = fixture.observe_due_alarm();
        tokio::pin!(alarm_fut);
        let (correlation_id, envelope) = {
            let recv_fut = receive_schedule_start(&mut sock_a, &org, &machine_a, &s_g9_a, &s4);
            tokio::pin!(recv_fut);
            tokio::select! {
                early = &mut alarm_fut => {
                    return Err(format!("S4 recovery alarm finished before StartScheduleRun crossed A: {early:?}").into());
                }
                received = &mut recv_fut => {
                    received?
                }
            }
        };
        assert_eq!(envelope.body.run_id, start_4.run_id);
        assert_eq!(envelope.body.attempt, start_4.attempt);
        let (moved, _) = reattach_and_bind_capturing(
            fixture,
            &mut owner_sock,
            &mut sock_b,
            &s_g9_a,
            &machine_b,
            "starting-b-10",
            0xd546,
        )
        .await?;
        reply_schedule_start(
            &mut sock_a,
            correlation_id,
            envelope,
            StartScheduleRunAdmission::CapacityFull,
        )
        .await?;
        alarm_fut.await?;
        moved
    };
    assert_eq!(s_g10_b.generation, AttachmentGeneration::try_from(10_u64)?);
    // Late CapacityFull from retired A(g9) MUST NOT transition Starting -> Retrying.
    assert_run_dispatched_attachment(fixture, &start_4.run_id, "starting", &machine_a, 9).await?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_no_pending_frames(&mut sock_b).await?;
    // At the 5-minute retry mark (where a buggy Retrying transition would dispatch to B)
    // and all subsequent recovery marks, ZERO actionable start may reach A or B.
    for mark in [due4 + FIVE_MINUTES, due4 + 481, due4 + 901] {
        advance_keeping_links_alive(
            fixture,
            mark,
            &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
        )
        .await?;
        fixture.observe_due_alarm().await?;
        assert_no_pending_frames(&mut sock_a).await?;
        assert_no_pending_frames(&mut sock_b).await?;
        assert_run_dispatched_attachment(fixture, &start_4.run_id, "starting", &machine_a, 9)
            .await?;
    }
    advance_keeping_links_alive(
        fixture,
        due4 + 956,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_no_pending_frames(&mut sock_b).await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_4, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g10_b,
        json!({"kind": "runShow", "runId": start_4.run_id}),
        0xd548,
    )
    .await?
    else {
        return Err("expected B(g10) runShow for S4".into());
    };
    assert_eq!(run_4.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 5. Positive control: valid CapacityFull while attachment B(g10) is current retries and finishes ---
    let due5 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s5, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g10_b,
        create_schedule_json(&s_g10_b.address, due5, 0xd54a)?,
        0xd54c,
    )
    .await?
    else {
        return Err("expected S5 Created".into());
    };
    let s5 = *s5;
    advance_keeping_links_alive(
        fixture,
        due5,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_5_busy) = futures_util::try_join!(fixture.observe_due_alarm(), async {
        let (correlation_id, envelope) =
            receive_schedule_start(&mut sock_b, &org, &machine_b, &s_g10_b, &s5).await?;
        reply_schedule_start(
            &mut sock_b,
            correlation_id,
            envelope,
            StartScheduleRunAdmission::CapacityFull,
        )
        .await
    })?;
    assert_run_dispatched_attachment(fixture, &start_5_busy.run_id, "retrying", &machine_b, 10)
        .await?;
    advance_keeping_links_alive(
        fixture,
        due5 + FIVE_MINUTES,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_5_retry) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_b, &org, &machine_b, &s_g10_b, &s5)
    )?;
    assert_eq!(start_5_retry.run_id, start_5_busy.run_id);
    assert_eq!(start_5_retry.attempt.get(), 1);
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_5_retry,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd54e,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_5_retry,
            ScheduleRunOutcome::TurnFinished {},
            0xd550,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_5, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g10_b,
        json!({"kind": "runShow", "runId": start_5_retry.run_id}),
        0xd552,
    )
    .await?
    else {
        return Err("expected B(g10) runShow for S5".into());
    };
    assert_eq!(run_5.state(), ScheduleRunStateKind::Finished);
    Ok(())
}
