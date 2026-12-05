//! Dual-host conformance proofs for:
//! 1. C3: `Starting` schedule attempt recovery attachment fencing (moved session
//!    and ABA same-physical-tuple higher-generation return do NOT redispatch a
//!    duplicate `StartScheduleRun`; run stays `Starting` then settles to
//!    `StartUnconfirmed` at takeup deadline while new occurrences succeed).
//! 2. C4: >100 queued messages (125) targeting `S` stream to already-connected
//!    `B` on `ReattachSession` without reconnecting `B` or sending any unrelated
//!    call on `B`, with exact original eligible IDs and zero lost/duplicate
//!    deliveries.
use std::collections::{BTreeSet, VecDeque};

use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, MacCall,
    MacCallKind, MacCallReply, Receipt, ReceiptBatch, ReceiptKind, ReceiptResult, TypedCallResult,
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

use super::{
    BoundSession, MACHINE_B, MACHINE_C, MachineHandle, PortableSessionFixture,
    advance_keeping_links_alive, assert_no_pending_frames, call_central, connect_ready_machine,
    install_owner_and_member_floors, owner_with_fresh_2fa, queue_direct_mail_id,
    reattach_and_bind_capturing, receive_delivery, register_ordinary, send_machine_frame, text,
    utc, uuid_key,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

const FIVE_MINUTES: i64 = 300;
const LARGE_BACKLOG_COUNT: usize = 125;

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

async fn accept_schedule_start(
    socket: &mut WebSocket,
    expected_org: &OrganizationId,
    expected_machine: &MachineHandle,
    expected_session: &BoundSession,
    expected_schedule: &ScheduleSummaryView,
) -> Result<StartScheduleRun> {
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
    let start = envelope.body;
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
                        admission: StartScheduleRunAdmission::Accepted,
                    },
                }),
            }),
        }),
    )
    .await?;
    Ok(start)
}

async fn send_receipt_batch_capturing(
    socket: &mut WebSocket,
    buf: &mut VecDeque<LinkFrame>,
    receipts: Vec<Receipt>,
    key: u32,
) -> Result<Vec<ReceiptResult>> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::Receipts {
            correlation_id: correlation.clone(),
            receipts: ReceiptBatch::new(receipts)?,
        }),
    )
    .await?;
    loop {
        match receive_frame(socket)
            .await
            .map_err(|e| format!("send_receipt_batch(key={key:#x}) failed: {e}"))?
        {
            LinkFrame::Data(DataFrame::ReceiptResults {
                correlation_id,
                results,
            }) if correlation_id == correlation => return Ok(results),
            frame @ LinkFrame::Data(DataFrame::Deliver { .. }) => buf.push_back(frame),
            other => {
                return Err(
                    format!("unexpected frame waiting for receipt batch: {other:?}").into(),
                );
            }
        }
    }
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

    // --- 1. Unconfirmed Starting attempt on A(g1) moved to B(g2): zero start on B -> StartUnconfirmed ---
    let due1 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s1, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g1,
        create_schedule_json(&s_g1.address, due1, 0xd512)?,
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
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g1, &s1)
    )?;
    assert_run_dispatched_attachment(fixture, &start_1.run_id, "starting", &machine_a, 1).await?;

    // Move S: A(g1) -> B(g2) while S1's run is still Starting!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g2, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g1,
        &machine_b,
        "starting-b-2",
        0xd516,
    )
    .await?;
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
        &s_g2,
        json!({"kind": "runShow", "runId": start_1.run_id}),
        0xd51c,
    )
    .await?
    else {
        return Err("expected B(g2) runShow for S1".into());
    };
    assert_eq!(run_1.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 2. ABA same physical tuple (machine_a, enrollment_a, "starting-s") at g3 -> g4 -> g5 ---
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g3, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g2,
        &machine_a,
        "starting-s",
        0xd520,
    )
    .await?;
    assert_eq!(s_g3.generation, AttachmentGeneration::try_from(3_u64)?);

    let due2 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s2, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g3,
        create_schedule_json(&s_g3.address, due2, 0xd524)?,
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
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g3, &s2)
    )?;
    assert_run_dispatched_attachment(fixture, &start_2.run_id, "starting", &machine_a, 3).await?;

    // Bounce A(g3) -> B(g4) -> A(g5) back to the EXACT same (machine_a, enrollment_a, "starting-s")!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g4, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g3,
        &machine_b,
        "starting-b-4",
        0xd528,
    )
    .await?;
    let (s_g5, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g4,
        &machine_a,
        "starting-s",
        0xd52c,
    )
    .await?;
    assert_eq!(s_g5.generation, AttachmentGeneration::try_from(5_u64)?);

    // Same physical tuple at g5 != dispatched g3 MUST NOT redispatch a duplicate start!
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
        &s_g5,
        json!({"kind": "runShow", "runId": start_2.run_id}),
        0xd530,
    )
    .await?
    else {
        return Err("expected A(g5) runShow for S2".into());
    };
    assert_eq!(run_2.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 3. Positive control: a fresh occurrence on moved A(g5) dispatches and finishes cleanly ---
    let due3 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s3, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g5,
        create_schedule_json(&s_g5.address, due3, 0xd534)?,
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
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g5, &s3)
    )?;
    assert_run_dispatched_attachment(fixture, &start_3.run_id, "starting", &machine_a, 5).await?;
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd538,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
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
        &mut sock_a,
        &org,
        &s_g5,
        json!({"kind": "runShow", "runId": start_3.run_id}),
        0xd53c,
    )
    .await?
    else {
        return Err("expected A(g5) runShow for S3".into());
    };
    assert_eq!(run_3.state(), ScheduleRunStateKind::Finished);
    Ok(())
}

pub async fn run_large_backlog_reattach_on_already_connected_b(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd601), true)
        .await?;
    let machine_c = fixture
        .enroll_machine(MACHINE_C, &uuid_key(0xd602), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    // Connect sock_b BEFORE queueing or reattaching; sock_b NEVER reconnects
    // and NEVER sends any unrelated request to trigger backlog delivery!
    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let mut sock_c = fixture.connect_machine(&machine_c.bearer, &[]).await?;

    let s_g1 = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "backlog-s", 0xd610).await?;
    let sender =
        register_ordinary(&mut sock_c, &org, &ws, &machine_c, "backlog-sender", 0xd612).await?;
    // Disconnect A so all 125 messages stay durably queued for S without A-side offers.
    drop(sock_a);

    let sent_at = utc(fixture.now_seconds())?;
    let mut expected_ids = BTreeSet::new();
    for index in 0..LARGE_BACKLOG_COUNT {
        let key = 0xd700 + u32::try_from(index * 2)?;
        let message_id = queue_direct_mail_id(
            &mut sock_c,
            &sender,
            &s_g1.address,
            &format!("backlog message #{index}"),
            sent_at,
            key,
        )
        .await?;
        assert!(expected_ids.insert(message_id));
    }
    assert_eq!(expected_ids.len(), LARGE_BACKLOG_COUNT);

    let queued_count = fixture
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_messages WHERE target_central_session_id=? AND state='queued'",
            args: vec![text(s_g1.central_session_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        queued_count,
        vec![vec![SqlValue::Integer(
            i64::try_from(LARGE_BACKLOG_COUNT)?.try_into()?
        )]]
    );

    // Move S: A(g1) -> already-connected B(g2) with NO reconnect and NO unrelated call on sock_b.
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g2, captured_b) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g1,
        &machine_b,
        "backlog-on-b",
        0xd620,
    )
    .await?;
    assert_eq!(s_g2.generation, AttachmentGeneration::try_from(2_u64)?);

    let mut b_buf = VecDeque::from(captured_b);
    let mut received_ids = BTreeSet::new();
    let now_ack = utc(fixture.now_seconds())?;
    let mut batch_index = 0_u32;
    // Per-socket direct mail offer capacity is `SOCKET_DIRECT_MAIL_LIMIT` (64).
    // Receive each window of up to `SOCKET_DIRECT_MAIL_LIMIT` offers and settle
    // its receipts on the SAME already-connected socket so Central's bounded-page
    // deferred refill streams all 125 messages (>100 WELCOME_PAGE_SIZE) without
    // reconnecting B or issuing any unrelated call!
    let window_limit = central_link_protocol::SOCKET_DIRECT_MAIL_LIMIT;
    while received_ids.len() < LARGE_BACKLOG_COUNT {
        let remaining = LARGE_BACKLOG_COUNT - received_ids.len();
        let target_batch = remaining.min(window_limit);
        let mut batch_ids = Vec::with_capacity(target_batch);
        while batch_ids.len() < target_batch {
            let (msg, target_gen) = match b_buf.pop_front() {
                Some(LinkFrame::Data(DataFrame::Deliver {
                    message,
                    target_generation,
                    ..
                })) => (message, target_generation),
                Some(other) => {
                    return Err(format!("unexpected frame buffered on B: {other:?}").into());
                }
                None => receive_delivery(&mut sock_b).await?,
            };
            assert_eq!(msg.target(), &s_g2.address);
            assert_eq!(target_gen, Some(s_g2.generation));
            let message_id = msg.message_id().clone();
            assert!(
                received_ids.insert(message_id.clone()),
                "duplicate backlog delivery for {message_id}"
            );
            batch_ids.push(message_id);
        }
        // Settle the received window on B(g2) in chunks <= MAX_RECEIPTS (64),
        // which frees socket offer slots and drives automatic deferred-page refill.
        let delivered_batch: Vec<Receipt> = batch_ids
            .iter()
            .map(|id| Receipt {
                message_id: id.clone(),
                kind: ReceiptKind::Delivered {
                    arrived_at: now_ack,
                },
                target_generation: Some(s_g2.generation),
            })
            .collect();
        let delivered_results = send_receipt_batch_capturing(
            &mut sock_b,
            &mut b_buf,
            delivered_batch,
            0xd900 + batch_index * 2,
        )
        .await?;
        assert!(
            delivered_results
                .iter()
                .all(|result| *result == ReceiptResult::Recorded),
            "expected all Delivered receipts Recorded, got {delivered_results:?}"
        );

        let seen_batch: Vec<Receipt> = batch_ids
            .iter()
            .map(|id| Receipt {
                message_id: id.clone(),
                kind: ReceiptKind::Seen {
                    completed_at: now_ack,
                },
                target_generation: Some(s_g2.generation),
            })
            .collect();
        let seen_results = send_receipt_batch_capturing(
            &mut sock_b,
            &mut b_buf,
            seen_batch,
            0xd901 + batch_index * 2,
        )
        .await?;
        assert!(
            seen_results
                .iter()
                .all(|result| *result == ReceiptResult::Recorded),
            "expected all Seen receipts Recorded, got {seen_results:?}"
        );
        batch_index += 1;
    }
    assert_eq!(received_ids, expected_ids);
    assert!(
        b_buf.is_empty(),
        "unexpected extra buffered deliveries on B: {b_buf:?}"
    );
    assert_no_pending_frames(&mut sock_b).await?;

    let remaining_queued = fixture
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_messages WHERE target_central_session_id=? AND state='queued'",
            args: vec![text(s_g1.central_session_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        remaining_queued,
        vec![vec![SqlValue::Integer(0_i64.try_into()?)]]
    );
    assert_no_pending_frames(&mut sock_b).await?;
    Ok(())
}
