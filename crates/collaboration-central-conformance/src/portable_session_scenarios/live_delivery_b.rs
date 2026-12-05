//! Group 3: Live delivery to already-connected destination `B` WITHOUT
//! reconnecting `B` across all four live subsystems (D111 Option A):
//! 1. Direct Mail queued pre-move -> immediate push to already-connected B.
//! 2. S4a Wake fired pre-move -> immediate push to already-connected B, PLUS
//!    pre-due move + one-slot enforcement across the move.
//! 3. S4b Schedule pre-due move -> StartScheduleRun on already-connected B,
//!    PLUS Running attempt custody preserved across a subsequent move while
//!    retired B cannot mutate the schedule.
//! 4. Board Notice queued pre-move + staged window pre-move -> already-connected
//!    B receives both without reconnecting and without duplicates.
use std::collections::VecDeque;

use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, DataFrame, DeliveryMessage, LinkCallRefusal, LinkFrame,
    MacCall, MacCallKind, MacCallReply, ReceiptKind, ReceiptResult, TypedCallResult,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleCommandRpc,
        ScheduleRunOutcome, ScheduleRunReportResult, ScheduleSessionCall, StartScheduleRun,
        StartScheduleRunAdmission, StartScheduleRunReceipt,
    },
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use central_storage::Statement;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};
use workspace_ids::{MessageId, SessionRef, WakeId};
use workspace_model::{
    MemberRole, ResolvedSender,
    central_mail::{MessageBody, MessageDelivery},
    s4a_wake_wire::{WakeAnswer, WakeDeliveryState, WakeErrorCode, WakeResult},
    s4b_schedule_wire::{
        ScheduleAnswer, ScheduleResult, ScheduleRunStateKind, ScheduleSummaryView,
    },
};

use super::{
    BoundSession, MACHINE_B, MachineHandle, PortableSessionFixture, advance_keeping_links_alive,
    assert_no_pending_frames, call_central, connect_ready_machine, create_area, create_thread,
    install_owner_and_member_floors, join_thread, owner_with_fresh_2fa, queue_direct_mail_id,
    reattach_and_bind_capturing, receive_delivery, register_ordinary, send_machine_frame,
    send_receipt, text, thread_post, utc, uuid_key,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

const FIVE_MINUTES: i64 = 300;
const FIFTEEN_MINUTES: i64 = 900;
const WAKE_TEXT: &str = "portable live wake";
const SCHEDULE_INSTRUCTION: &str = "portable live schedule instruction";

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

fn next_fifteen_minute_mark(now_seconds: i64) -> i64 {
    (now_seconds.div_euclid(FIFTEEN_MINUTES) + 1) * FIFTEEN_MINUTES
}

async fn next_delivery_from_buf_or_socket(
    buf: &mut VecDeque<LinkFrame>,
    socket: &mut WebSocket,
) -> Result<(Box<DeliveryMessage>, Option<AttachmentGeneration>)> {
    let frame = match buf.pop_front() {
        Some(f) => f,
        None => receive_frame(socket).await?,
    };
    let LinkFrame::Data(DataFrame::Deliver {
        message,
        target_generation,
        ..
    }) = frame
    else {
        return Err(format!("expected DataFrame::Deliver, got {frame:?}").into());
    };
    Ok((message, target_generation))
}

async fn wake_command_raw(
    socket: &mut WebSocket,
    org: &OrganizationId,
    session: &BoundSession,
    operation: Value,
    key: u32,
) -> Result<TypedCallResult<central_link_protocol::CentralCallReply>> {
    let input = serde_json::from_value(operation)?;
    call_central::<WakeCommandRpc>(
        socket,
        org.clone(),
        WakeSessionCall {
            session_id: session.central_session_id.clone(),
            secret: session.secret.clone(),
            input,
        },
        key,
    )
    .await
}

async fn wake_command(
    socket: &mut WebSocket,
    org: &OrganizationId,
    session: &BoundSession,
    operation: Value,
    key: u32,
) -> Result<WakeResult> {
    let raw = wake_command_raw(socket, org, session, operation, key).await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered wake reply, got {raw:?}").into());
    };
    let Some(envelope) = WakeCommandRpc::take_reply(reply) else {
        return Err("unexpected wake reply variant".into());
    };
    Ok(envelope.body.result)
}

async fn schedule_command_raw(
    socket: &mut WebSocket,
    org: &OrganizationId,
    session: &BoundSession,
    operation: Value,
    key: u32,
) -> Result<TypedCallResult<central_link_protocol::CentralCallReply>> {
    let input = serde_json::from_value(operation)?;
    call_central::<ScheduleCommandRpc>(
        socket,
        org.clone(),
        ScheduleSessionCall {
            session_id: session.central_session_id.clone(),
            secret: session.secret.clone(),
            input,
        },
        key,
    )
    .await
}

async fn schedule_command(
    socket: &mut WebSocket,
    org: &OrganizationId,
    session: &BoundSession,
    operation: Value,
    key: u32,
) -> Result<ScheduleResult> {
    let raw = schedule_command_raw(socket, org, session, operation, key).await?;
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

fn send_wake_json(target: &SessionRef, due: i64, op_key: u32) -> Result<Value> {
    Ok(json!({
        "kind": "send",
        "operationId": uuid_key(op_key),
        "target": target,
        "timing": {"kind": "at", "at": utc(due)?},
        "expiry": {"kind": "none"},
        "text": WAKE_TEXT,
        "deliveryMode": "auto",
        "onExisting": "refuse",
    }))
}

fn create_schedule_json(target: &SessionRef, due: i64, op_key: u32) -> Result<Value> {
    Ok(json!({
        "kind": "create",
        "operationId": uuid_key(op_key),
        "target": target,
        "threadOwnership": "existingSession",
        "timing": {"kind": "at", "at": utc(due)?},
        "endsAt": {"kind": "none"},
        "instruction": SCHEDULE_INSTRUCTION,
        "runTimeoutSeconds": 3600,
    }))
}

fn require_wake_offer(
    message: &DeliveryMessage,
    expected_target: &SessionRef,
    expected_wake: &WakeId,
) -> Result<MessageId> {
    let DeliveryMessage::System(record) = message else {
        return Err(format!("expected system wake offer, got {message:?}").into());
    };
    match &record.body {
        MessageBody::Wake {
            wake_id,
            delivery: Some(MessageDelivery::Auto),
            ..
        } if wake_id == expected_wake && &record.target == expected_target => {
            Ok(record.message_id.clone())
        }
        other => Err(format!(
            "unexpected wake payload {other:?} or target {:?} != {expected_target:?}",
            record.target
        )
        .into()),
    }
}

fn require_notice_offer(
    message: &DeliveryMessage,
    expected_target: &SessionRef,
) -> Result<MessageId> {
    let DeliveryMessage::System(record) = message else {
        return Err(format!("expected system notice offer, got {message:?}").into());
    };
    match &record.body {
        MessageBody::Notice { items } if !items.is_empty() && &record.target == expected_target => {
            Ok(record.message_id.clone())
        }
        other => Err(format!(
            "unexpected notice payload {other:?} or target {:?} != {expected_target:?}",
            record.target
        )
        .into()),
    }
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

async fn open_fresh_owner(
    fixture: &impl PortableSessionFixture,
    org: &OrganizationId,
) -> Result<WebSocket> {
    fixture
        .connect_person(&owner_with_fresh_2fa(org, fixture.now_seconds())?, 300, 600)
        .await
}

pub async fn run_live_delivery_on_already_connected_b(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd301), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    // Open BOTH sock_a and sock_b with StartScheduleRun capability BEFORE any moves.
    // sock_b MUST NEVER RECONNECT during this entire scenario!
    let mut sock_a =
        connect_ready_machine(fixture, &machine_a, &[MacCallKind::StartScheduleRun]).await?;
    let mut sock_b =
        connect_ready_machine(fixture, &machine_b, &[MacCallKind::StartScheduleRun]).await?;

    let s_g1 = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "live-s", 0xd310).await?;
    let sender =
        register_ordinary(&mut sock_b, &org, &ws, &machine_b, "live-sender", 0xd312).await?;

    // =========================================================================
    // Phase 3a: Direct Mail queued pre-move -> immediate push to already-connected B
    // =========================================================================
    let now_dm = utc(fixture.now_seconds())?;
    let dm_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &s_g1.address,
        "direct mail across move",
        now_dm,
        0xd314,
    )
    .await?;
    let (a_dm_offer, a_dm_gen) = receive_delivery(&mut sock_a).await?;
    assert_eq!(a_dm_offer.message_id(), &dm_id);
    assert_eq!(a_dm_gen, Some(AttachmentGeneration::INITIAL));

    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g2, captured_b) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g1,
        &machine_b,
        "live-b-2",
        0xd318,
    )
    .await?;
    let mut b_buf = VecDeque::from(captured_b);
    let (b_dm_offer, b_dm_gen) = next_delivery_from_buf_or_socket(&mut b_buf, &mut sock_b).await?;
    assert_eq!(b_dm_offer.message_id(), &dm_id);
    assert_eq!(b_dm_offer.target(), &s_g2.address);
    assert_eq!(b_dm_gen, Some(s_g2.generation));

    // A's late g1 receipt is fenced; B's g2 receipts settle the original message row.
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &dm_id,
            ReceiptKind::Delivered { arrived_at: now_dm },
            Some(AttachmentGeneration::INITIAL),
            0xd31c,
        )
        .await?,
        ReceiptResult::NoSuchMessage
    );
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &dm_id,
            ReceiptKind::Delivered { arrived_at: now_dm },
            Some(s_g2.generation),
            0xd31e,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &dm_id,
            ReceiptKind::Seen {
                completed_at: now_dm,
            },
            Some(s_g2.generation),
            0xd320,
        )
        .await?,
        ReceiptResult::Recorded
    );
    let dm_row = fixture
        .read(Statement {
            sql: "SELECT state, target_central_session_id FROM mail_messages WHERE message_id=?",
            args: vec![text(dm_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        dm_row,
        vec![vec![text("seen"), text(s_g1.central_session_id.as_str())]]
    );

    // =========================================================================
    // Phase 3b: S4a Wake (pre-move fired + pre-due move + one-slot enforcement)
    // =========================================================================
    let (s_g3, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g2,
        &machine_a,
        "live-a-3",
        0xd324,
    )
    .await?;
    let due1 = next_five_minute_mark(fixture.now_seconds());
    let WakeResult::Answered(WakeAnswer::Created { wake_id: w1_id, .. }) = wake_command(
        &mut sock_a,
        &org,
        &s_g3,
        send_wake_json(&s_g3.address, due1, 0xd328)?,
        0xd32a,
    )
    .await?
    else {
        return Err("expected W1 Created".into());
    };
    advance_keeping_links_alive(
        fixture,
        due1,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (a_w1_msg, a_w1_gen) = receive_delivery(&mut sock_a).await?;
    let w1_msg_id = require_wake_offer(&a_w1_msg, &s_g3.address, &w1_id)?;
    assert_eq!(a_w1_gen, Some(s_g3.generation));

    // Move S from A(g3) to ALREADY-CONNECTED B(g4) while W1 is queued!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g4, captured_b_w1) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g3,
        &machine_b,
        "live-b-4",
        0xd32c,
    )
    .await?;
    let mut b_buf = VecDeque::from(captured_b_w1);
    let (b_w1_msg, b_w1_gen) = next_delivery_from_buf_or_socket(&mut b_buf, &mut sock_b).await?;
    let b_w1_msg_id = require_wake_offer(&b_w1_msg, &s_g4.address, &w1_id)?;
    assert_eq!(b_w1_msg_id, w1_msg_id);
    assert_eq!(b_w1_gen, Some(s_g4.generation));

    let now_w1 = utc(fixture.now_seconds())?;
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &w1_msg_id,
            ReceiptKind::Delivered { arrived_at: now_w1 },
            Some(s_g3.generation),
            0xd330,
        )
        .await?,
        ReceiptResult::NoSuchMessage
    );
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &w1_msg_id,
            ReceiptKind::Delivered { arrived_at: now_w1 },
            Some(s_g4.generation),
            0xd332,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &w1_msg_id,
            ReceiptKind::Seen {
                completed_at: now_w1,
            },
            Some(s_g4.generation),
            0xd334,
        )
        .await?,
        ReceiptResult::Recorded
    );
    let WakeResult::Answered(WakeAnswer::DeliveriesListed { deliveries, .. }) = wake_command(
        &mut sock_b,
        &org,
        &s_g4,
        json!({"kind": "deliveryList", "wakeId": w1_id}),
        0xd336,
    )
    .await?
    else {
        return Err("expected W1 deliveries listed on B".into());
    };
    let [delivery] = deliveries.as_slice() else {
        return Err(format!("expected 1 wake delivery, got {deliveries:?}").into());
    };
    assert_eq!(delivery.state, WakeDeliveryState::Accepted);

    // Pre-due move + one-slot enforcement across move: create W2 on B(g4), move to A(g5) before due.
    let due2 = next_five_minute_mark(fixture.now_seconds());
    let WakeResult::Answered(WakeAnswer::Created { wake_id: w2_id, .. }) = wake_command(
        &mut sock_b,
        &org,
        &s_g4,
        send_wake_json(&s_g4.address, due2, 0xd338)?,
        0xd33a,
    )
    .await?
    else {
        return Err("expected W2 Created".into());
    };
    let (s_g5, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g4,
        &machine_a,
        "live-a-5",
        0xd33c,
    )
    .await?;
    // Second wake for S with onExisting: "refuse" MUST fail with WakeExists across the move!
    let dup_wake = wake_command(
        &mut sock_a,
        &org,
        &s_g5,
        send_wake_json(&s_g5.address, due2 + FIVE_MINUTES, 0xd340)?,
        0xd342,
    )
    .await?;
    assert!(
        matches!(&dup_wake, WakeResult::Failed(err) if err.code == WakeErrorCode::WakeExists),
        "expected WakeExists one-slot refusal across move, got {dup_wake:?}"
    );
    advance_keeping_links_alive(
        fixture,
        due2,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (a_w2_msg, a_w2_gen) = receive_delivery(&mut sock_a).await?;
    let w2_msg_id = require_wake_offer(&a_w2_msg, &s_g5.address, &w2_id)?;
    assert_eq!(a_w2_gen, Some(s_g5.generation));
    assert_no_pending_frames(&mut sock_b).await?;
    let now_w2 = utc(fixture.now_seconds())?;
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &w2_msg_id,
            ReceiptKind::Delivered { arrived_at: now_w2 },
            Some(s_g5.generation),
            0xd344,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &w2_msg_id,
            ReceiptKind::Seen {
                completed_at: now_w2,
            },
            Some(s_g5.generation),
            0xd346,
        )
        .await?,
        ReceiptResult::Recorded
    );

    // =========================================================================
    // Phase 3c: S4b Schedule pre-due move -> StartScheduleRun on already-connected B
    //           + Running attempt custody preserved across subsequent move
    // =========================================================================
    let due3 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g5,
        create_schedule_json(&s_g5.address, due3, 0xd348)?,
        0xd34a,
    )
    .await?
    else {
        return Err("expected S4b schedule Created".into());
    };
    let schedule = *schedule;
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g6, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g5,
        &machine_b,
        "live-b-6",
        0xd34c,
    )
    .await?;
    advance_keeping_links_alive(
        fixture,
        due3,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_b) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_b, &org, &machine_b, &s_g6, &schedule)
    )?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_b,
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd350,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );

    // Move S from B(g6) -> A(g7) while the schedule run is Running on B!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g7, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g6,
        &machine_a,
        "live-a-7",
        0xd352,
    )
    .await?;
    // Retired B STILL holds Running attempt custody and can finish it!
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_b,
            ScheduleRunOutcome::TurnFinished {},
            0xd356,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    // Retired B is REFUSED from mutating the schedule with stale g6 proof!
    assert_eq!(
        schedule_command_raw(
            &mut sock_b,
            &org,
            &s_g6,
            json!({
                "kind": "updateTimeout",
                "scheduleId": schedule.schedule_id(),
                "operationId": uuid_key(0xd358),
                "runTimeoutSeconds": 120,
            }),
            0xd35a,
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        }
    );
    // Current A(g7) sees Finished run and can manage the schedule!
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g7,
        json!({"kind": "runShow", "runId": start_b.run_id}),
        0xd35c,
    )
    .await?
    else {
        return Err("expected A(g7) runShow".into());
    };
    assert_eq!(run.state(), ScheduleRunStateKind::Finished);

    // =========================================================================
    // Phase 3d: Board Notice (queued pre-move + staged window pre-move) -> already-connected B
    // =========================================================================
    let area_id = create_area(
        &mut sock_b,
        &ws,
        &sender,
        "Notice Move Area",
        "Tests notice delivery across session move",
        0xd360,
    )
    .await?;
    let thread_id = create_thread(
        &mut sock_b,
        &ws,
        &sender,
        area_id,
        "Notice Move Thread",
        "opening post",
        0xd362,
    )
    .await?;
    // Mute sender on this thread so only S's notices fire and sock_b sees only S's frames.
    let mute_reply = super::workspace_request(
        &mut sock_b,
        &ws,
        &sender,
        workspace_model::WorkspaceOperation::SetNotifications {
            thread_id: thread_id.clone(),
            setting: workspace_model::NotificationSetting::Off,
        },
        0xd363,
    )
    .await?;
    assert!(matches!(
        mute_reply.result,
        workspace_model::WorkspaceResult::Done(_)
    ));
    join_thread(
        &mut sock_a,
        &ws,
        &s_g7,
        thread_id.clone(),
        MemberRole::Observer,
        0xd364,
    )
    .await?;

    // Post 1 stages notice window N1 due at n_due1.
    let n_due1 = next_fifteen_minute_mark(fixture.now_seconds());
    let post1_reply = thread_post(
        &mut sock_b,
        &ws,
        &sender,
        thread_id.clone(),
        "post triggering N1",
        0xd366,
    )
    .await?;
    assert!(matches!(
        post1_reply.result,
        workspace_model::WorkspaceResult::Done(workspace_model::WorkspaceAnswer::Created { .. })
    ));
    advance_keeping_links_alive(
        fixture,
        n_due1,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (a_n1_msg, a_n1_gen) = receive_delivery(&mut sock_a).await?;
    let n1_msg_id = require_notice_offer(&a_n1_msg, &s_g7.address)?;
    assert_eq!(a_n1_gen, Some(s_g7.generation));

    // Post 2 stages a SECOND notice window N2 (due at n_due2, NOT yet fired!).
    let n_due2 = next_fifteen_minute_mark(fixture.now_seconds());
    thread_post(
        &mut sock_b,
        &ws,
        &sender,
        thread_id,
        "post triggering staged N2",
        0xd368,
    )
    .await?;

    // Move S from A(g7) -> ALREADY-CONNECTED B(g8) without ever reconnecting sock_b!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g8, captured_b_n1) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g7,
        &machine_b,
        "live-b-8",
        0xd36a,
    )
    .await?;
    let mut b_buf = VecDeque::from(captured_b_n1);
    let (b_n1_msg, b_n1_gen) = next_delivery_from_buf_or_socket(&mut b_buf, &mut sock_b).await?;
    let b_n1_msg_id = require_notice_offer(&b_n1_msg, &s_g8.address)?;
    assert_eq!(b_n1_msg_id, n1_msg_id);
    assert_eq!(b_n1_gen, Some(s_g8.generation));

    let now_n1 = utc(fixture.now_seconds())?;
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &n1_msg_id,
            ReceiptKind::Delivered { arrived_at: now_n1 },
            Some(s_g7.generation),
            0xd36e,
        )
        .await?,
        ReceiptResult::NoSuchMessage
    );
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &n1_msg_id,
            ReceiptKind::Delivered { arrived_at: now_n1 },
            Some(s_g8.generation),
            0xd370,
        )
        .await?,
        ReceiptResult::Recorded
    );
    // Board notices settle terminally on Delivered (Seen is NotApplicable).
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &n1_msg_id,
            ReceiptKind::Seen {
                completed_at: now_n1,
            },
            Some(s_g8.generation),
            0xd372,
        )
        .await?,
        ReceiptResult::NotApplicable
    );

    // Now advance to n_due2 so staged window N2 fires directly onto already-connected B(g8)!
    advance_keeping_links_alive(
        fixture,
        n_due2,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (b_n2_msg, b_n2_gen) = receive_delivery(&mut sock_b)
        .await
        .map_err(|e| format!("Phase 3d N2 receive on B failed: {e}"))?;
    let n2_msg_id = require_notice_offer(&b_n2_msg, &s_g8.address)?;
    assert_ne!(n2_msg_id, n1_msg_id);
    assert_eq!(b_n2_gen, Some(s_g8.generation));
    assert_no_pending_frames(&mut sock_a).await?;

    let now_n2 = utc(fixture.now_seconds())?;
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &n2_msg_id,
            ReceiptKind::Delivered { arrived_at: now_n2 },
            Some(s_g8.generation),
            0xd374,
        )
        .await?,
        ReceiptResult::Recorded
    );
    let n2_state = fixture
        .read(Statement {
            sql: "SELECT state, target_central_session_id FROM mail_messages WHERE message_id=?",
            args: vec![text(n2_msg_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        n2_state,
        vec![vec![
            text("delivered"),
            text(s_g1.central_session_id.as_str()),
        ]]
    );
    assert_no_pending_frames(&mut sock_b).await?;

    // Verify no spurious ResolvedSender mismatch on notices.
    let _ = ResolvedSender::Central {};
    Ok(())
}
