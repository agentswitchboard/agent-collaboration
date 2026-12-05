//! A fired wake reaches its target Mac over the machine link as a Central
//! system message, settles on the Mac's receipt, waits for a reconnect, and
//! expires 24 hours after it fired (wakes/DEL-02). Both production hosts run
//! these journeys through their own `ApprovalLinkFixture`.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, heartbeat, receive_frame, send_frame},
    machine_link_boundary::mail_fixture_correlation,
    session_admission_scenarios::{bind, write},
};
use central_link_protocol::{
    DataFrame, DeliveryMessage, LinkFrame, Receipt, ReceiptBatch, ReceiptKind, ReceiptResult,
    SessionRequestProof,
};
use central_storage::{SqlValue, Statement};
use reqwest_websocket::{CloseCode, WebSocket};
use workspace_ids::{MessageId, SessionRef, WakeId};
use workspace_model::{
    ResolvedSender,
    central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
        MessageBody, MessageRefusal,
    },
};

const WAKE_TEXT: &str = "wake for the delivery journey";
const EXPIRED_24_HOURS: &str = "expired24Hours";
const FIVE_MINUTES: i64 = 300;

/// How the target Mac answers the wake it was offered.
#[derive(Clone, Copy, Debug)]
pub enum WakeReceipt {
    Delivered,
    Refused,
}

impl WakeReceipt {
    fn kind(self, arrived_at: chrono::DateTime<chrono::Utc>) -> ReceiptKind {
        match self {
            Self::Delivered => ReceiptKind::Delivered { arrived_at },
            Self::Refused => ReceiptKind::Refused {
                reason: MessageRefusal::UnknownSession,
            },
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Delivered => Self::Refused,
            Self::Refused => Self::Delivered,
        }
    }

    /// The settled mail row: its state, failure reason and no remaining expiry.
    fn settled_row(self) -> Result<Vec<SqlValue>> {
        Ok(match self {
            Self::Delivered => vec![text("delivered"), SqlValue::Null, count(0)?],
            Self::Refused => vec![text("failed"), text("unknownSession"), count(0)?],
        })
    }
}

/// The Mac is connected when the wake fires: Central offers it at once, the
/// Mac's receipt settles the mail row and retires its expiry, and a replayed
/// or contradicting receipt changes nothing.
pub async fn fired_wake_is_offered_live_and_settles(
    fixture: &impl ApprovalLinkFixture,
    receipt: WakeReceipt,
) -> Result<()> {
    let session = target_session(fixture)?;
    let mut socket = fixture.connect_without_capabilities().await?;
    let proof = register_wake_target(fixture, &mut socket, &session).await?;
    let (wake_id, due) =
        set_wake(&mut socket, &session, &proof, 0x7a02, fixture.now_seconds()).await?;

    fire(fixture, due).await?;
    let message_id = offered_wake(&mut socket, &session, &wake_id).await?;
    assert_eq!(stored_mail(fixture, &message_id).await?, queued_row()?);

    let arrived_at = utc(fixture.now_seconds())?;
    let first = settle(&mut socket, &message_id, receipt.kind(arrived_at), 0x7a03).await?;
    assert_eq!(first, ReceiptResult::Recorded);
    assert_eq!(
        stored_mail(fixture, &message_id).await?,
        receipt.settled_row()?
    );
    let replayed = settle(&mut socket, &message_id, receipt.kind(arrived_at), 0x7a04).await?;
    assert_eq!(replayed, ReceiptResult::Recorded);
    let contradicting = settle(
        &mut socket,
        &message_id,
        receipt.other().kind(arrived_at),
        0x7a05,
    )
    .await?;
    assert_eq!(contradicting, ReceiptResult::AlreadySettled);
    assert_eq!(
        stored_mail(fixture, &message_id).await?,
        receipt.settled_row()?
    );
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// The Mac is offline when the wake fires: the wake stays queued and is the
/// first thing offered after Welcome when the Mac reconnects within 24 hours.
pub async fn fired_wake_waits_for_a_reconnect_within_24_hours(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let session = target_session(fixture)?;
    let mut setup = fixture.connect_without_capabilities().await?;
    let proof = register_wake_target(fixture, &mut setup, &session).await?;
    let (wake_id, due) =
        set_wake(&mut setup, &session, &proof, 0x7a12, fixture.now_seconds()).await?;
    setup.close(CloseCode::Normal, None).await?;

    fire(fixture, due).await?;
    let message_id = fired_wake_message(fixture, &wake_id).await?;
    assert_eq!(stored_mail(fixture, &message_id).await?, queued_row()?);

    fixture.advance(6 * 60 * 60).await?;
    let mut reconnected = fixture.connect_without_capabilities().await?;
    assert_eq!(
        offered_wake(&mut reconnected, &session, &wake_id).await?,
        message_id
    );
    let arrived_at = utc(fixture.now_seconds())?;
    let result = settle(
        &mut reconnected,
        &message_id,
        WakeReceipt::Delivered.kind(arrived_at),
        0x7a13,
    )
    .await?;
    assert_eq!(result, ReceiptResult::Recorded);
    assert_eq!(
        stored_mail(fixture, &message_id).await?,
        WakeReceipt::Delivered.settled_row()?
    );
    heartbeat(&mut reconnected).await?;
    reconnected.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// No Mac takes the wake for 24 hours: it is cancelled as expired, is never
/// offered again, and a late receipt reports it as already settled.
pub async fn undelivered_wake_expires_after_24_hours(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let session = target_session(fixture)?;
    let mut setup = fixture.connect_without_capabilities().await?;
    let proof = register_wake_target(fixture, &mut setup, &session).await?;
    let (wake_id, due) =
        set_wake(&mut setup, &session, &proof, 0x7a22, fixture.now_seconds()).await?;
    setup.close(CloseCode::Normal, None).await?;

    fire(fixture, due).await?;
    let message_id = fired_wake_message(fixture, &wake_id).await?;
    let deadline = delivery_deadline(fixture, &message_id).await?;
    let one_second_before = deadline - fixture.now_seconds() - 1;
    fixture
        .advance(u64::try_from(one_second_before).map_err(|_| "deadline is in the past")?)
        .await?;
    assert_eq!(stored_mail(fixture, &message_id).await?, queued_row()?);

    fixture.advance(1).await?;
    fixture.observe_due_alarm().await?;
    assert_eq!(
        stored_mail(fixture, &message_id).await?,
        [text("cancelled"), text(EXPIRED_24_HOURS), count(0)?]
    );

    let mut late = fixture.connect_without_capabilities().await?;
    // Nothing is offered after Welcome: the heartbeat answers first.
    heartbeat(&mut late).await?;
    let arrived_at = utc(fixture.now_seconds())?;
    let result = settle(
        &mut late,
        &message_id,
        WakeReceipt::Delivered.kind(arrived_at),
        0x7a23,
    )
    .await?;
    assert_eq!(result, ReceiptResult::AlreadySettled);
    late.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// A receipt Central applies after the wake's deadline, before its expiry alarm runs.
#[derive(Clone, Copy, Debug)]
pub enum LateWakeReceipt {
    /// Delivered, with the Mac reporting its real arrival a second before the deadline.
    DeliveredArrivingBeforeDeadline,
    /// Delivered, with the Mac reporting arrival at the deadline.
    DeliveredArrivingAtDeadline,
    Refused,
}

impl LateWakeReceipt {
    fn kind(self, deadline_seconds: i64) -> Result<ReceiptKind> {
        Ok(match self {
            Self::DeliveredArrivingBeforeDeadline => ReceiptKind::Delivered {
                arrived_at: utc(deadline_seconds - 1)?,
            },
            Self::DeliveredArrivingAtDeadline => ReceiptKind::Delivered {
                arrived_at: utc(deadline_seconds)?,
            },
            Self::Refused => WakeReceipt::Refused.kind(utc(deadline_seconds)?),
        })
    }
}

/// Central's clock alone ends the 24-hour window. A receipt it applies after
/// the deadline expires the wake in the same transaction, even when the expiry
/// alarm has not run and whatever arrival time the Mac reports.
pub async fn late_wake_receipt_expires_the_wake_before_its_alarm(
    fixture: &impl ApprovalLinkFixture,
    receipt: LateWakeReceipt,
) -> Result<()> {
    let (session, wake_id, message_id, deadline) = fire_offline_wake(fixture, 0x7a31).await?;
    // The Mac reconnects a second before the deadline and is offered the wake.
    fixture.set_wall_seconds(deadline - 1).await?;
    let mut late = fixture.connect_without_capabilities().await?;
    assert_eq!(
        offered_wake(&mut late, &session, &wake_id).await?,
        message_id
    );

    // It answers only after the deadline. Only the wall clock moves, so the
    // expiry alarm stays pending until the receipt arrives.
    fixture.set_wall_seconds(deadline + 1).await?;
    assert_eq!(
        stored_mail(fixture, &message_id).await?,
        queued_row()?,
        "the expiry alarm must still be pending when the late receipt arrives"
    );
    let first = settle(&mut late, &message_id, receipt.kind(deadline)?, 0x7a34).await?;
    assert_eq!(first, ReceiptResult::AlreadySettled);
    let expired = [text("cancelled"), text(EXPIRED_24_HOURS), count(0)?];
    assert_eq!(stored_mail(fixture, &message_id).await?, expired);
    let replayed = settle(&mut late, &message_id, receipt.kind(deadline)?, 0x7a35).await?;
    assert_eq!(replayed, ReceiptResult::AlreadySettled);
    assert_eq!(stored_mail(fixture, &message_id).await?, expired);
    late.close(CloseCode::Normal, None).await?;

    // Nothing is offered after the deadline: the heartbeat answers first.
    let mut reconnected = fixture.connect_without_capabilities().await?;
    heartbeat(&mut reconnected).await?;
    reconnected.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// A receipt Central applies one millisecond before the deadline still settles the wake.
pub async fn wake_receipt_before_its_deadline_is_recorded(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let (session, wake_id, message_id, deadline) = fire_offline_wake(fixture, 0x7a41).await?;
    fixture.set_wall_millis(deadline * 1000 - 1).await?;

    let mut reconnected = fixture.connect_without_capabilities().await?;
    assert_eq!(
        offered_wake(&mut reconnected, &session, &wake_id).await?,
        message_id
    );
    let arrived_at = utc(deadline - 1)?;
    let result = settle(
        &mut reconnected,
        &message_id,
        WakeReceipt::Delivered.kind(arrived_at),
        0x7a44,
    )
    .await?;
    assert_eq!(result, ReceiptResult::Recorded);
    assert_eq!(
        stored_mail(fixture, &message_id).await?,
        WakeReceipt::Delivered.settled_row()?
    );
    heartbeat(&mut reconnected).await?;
    reconnected.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Sets and fires a wake while its Mac is offline. Returns the queued wake mail and its deadline in seconds.
async fn fire_offline_wake(
    fixture: &impl ApprovalLinkFixture,
    key: u32,
) -> Result<(SessionRef, WakeId, MessageId, i64)> {
    let session = target_session(fixture)?;
    let mut setup = fixture.connect_without_capabilities().await?;
    let proof = register_wake_target(fixture, &mut setup, &session).await?;
    let (wake_id, due) =
        set_wake(&mut setup, &session, &proof, key + 1, fixture.now_seconds()).await?;
    setup.close(CloseCode::Normal, None).await?;
    fire(fixture, due).await?;
    let message_id = fired_wake_message(fixture, &wake_id).await?;
    assert_eq!(stored_mail(fixture, &message_id).await?, queued_row()?);
    let deadline = delivery_deadline(fixture, &message_id).await?;
    Ok((session, wake_id, message_id, deadline))
}

fn target_session(fixture: &impl ApprovalLinkFixture) -> Result<SessionRef> {
    Ok(SessionRef {
        machine_id: fixture.target()?.machine_id,
        session_id: "wake-delivery-target".to_owned().try_into()?,
    })
}

async fn register_wake_target(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    session: &SessionRef,
) -> Result<SessionRequestProof> {
    let (address, proof) = bind(
        socket,
        &fixture.target()?.organization_id,
        &session.machine_id,
        session.session_id.as_str(),
    )
    .await?;
    assert_eq!(&address, session);
    Ok(proof)
}

/// Sets a wake on the next five-minute mark that is outside the Engine's
/// look-ahead, so it cannot fire before the journey moves the clock.
async fn set_wake(
    socket: &mut WebSocket,
    session: &SessionRef,
    proof: &SessionRequestProof,
    key: u32,
    now_seconds: i64,
) -> Result<(WakeId, i64)> {
    let look_ahead = central_engine_model::DueBatchPolicy::DEFAULT
        .look_ahead
        .num_seconds();
    let mut due = (now_seconds / FIVE_MINUTES + 1) * FIVE_MINUTES;
    if due - now_seconds <= look_ahead {
        due += FIVE_MINUTES;
    }
    let due_at = utc(due)?;
    let request = CentralMailRequest {
        request_id: format!("019f0000-0000-7000-8000-{key:012x}").parse()?,
        operation: CentralMailOperation::SetWake {
            target: session.clone(),
            due_at,
            text: WAKE_TEXT.to_owned().try_into()?,
        },
    };
    let reply = write(socket, key, session, Some(proof), &request).await?;
    match reply {
        CentralMailResult::Done(CentralMailAnswer::WakeSet {
            wake_id,
            due_at: answered,
        }) if answered == due_at => Ok((wake_id, due)),
        other => Err(format!("the wake was not set: {other:?}").into()),
    }
}

async fn fire(fixture: &impl ApprovalLinkFixture, due: i64) -> Result<()> {
    let wait = u64::try_from(due - fixture.now_seconds()).map_err(|_| "the wake is overdue")?;
    fixture.advance(wait).await?;
    fixture.observe_due_alarm().await
}

/// The next frame is the wake's offer: a Central system message to the
/// target session, carrying the wake, with no direct-message time left.
async fn offered_wake(
    socket: &mut WebSocket,
    session: &SessionRef,
    wake_id: &WakeId,
) -> Result<MessageId> {
    let frame = receive_frame(socket).await?;
    let LinkFrame::Data(DataFrame::Deliver {
        message,
        sender: ResolvedSender::Central {},
        time_left: None,
        ..
    }) = &frame
    else {
        return Err(format!("expected a Central wake offer, got {frame:?}").into());
    };
    let DeliveryMessage::System(record) = message.as_ref() else {
        return Err(format!("a wake must be offered as a system message: {frame:?}").into());
    };
    match &record.body {
        MessageBody::Wake {
            wake_id: offered,
            text,
            delivery: None,
            generation_guard: None,
        } if offered == wake_id && text.as_str() == WAKE_TEXT && &record.target == session => {
            Ok(record.message_id.clone())
        }
        _ => Err(format!("the offer did not carry the fired wake: {frame:?}").into()),
    }
}

pub(crate) async fn settle(
    socket: &mut WebSocket,
    message_id: &MessageId,
    kind: ReceiptKind,
    key: u32,
) -> Result<ReceiptResult> {
    settle_with_generation(socket, message_id, kind, None, key).await
}

pub(crate) async fn settle_with_generation(
    socket: &mut WebSocket,
    message_id: &MessageId,
    kind: ReceiptKind,
    target_generation: Option<central_link_protocol::AttachmentGeneration>,
    key: u32,
) -> Result<ReceiptResult> {
    let correlation = mail_fixture_correlation(key)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::Receipts {
            correlation_id: correlation.clone(),
            receipts: ReceiptBatch::new(vec![Receipt {
                message_id: message_id.clone(),
                kind,
                target_generation,
            }])?,
        }),
    )
    .await?;
    match receive_frame(socket).await? {
        LinkFrame::Data(DataFrame::ReceiptResults {
            correlation_id,
            results,
        }) if correlation_id == correlation => match results.as_slice() {
            [result] => Ok(*result),
            _ => Err(format!("expected one receipt result, got {results:?}").into()),
        },
        other => Err(format!("expected the receipt results, got {other:?}").into()),
    }
}

/// The wake mail's state, failure reason and its count of expiry due entries.
async fn stored_mail(
    fixture: &impl ApprovalLinkFixture,
    message_id: &MessageId,
) -> Result<Vec<SqlValue>> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT m.state, m.failure_reason, (SELECT COUNT(*) FROM engine_due_entries d WHERE d.work_kind='system_message_expiry' AND d.subject_key=m.message_id) FROM mail_messages m WHERE m.message_id=? AND m.message_kind='wake'",
            args: vec![text(message_id.as_str())],
        })
        .await?;
    match rows.rows.as_slice() {
        [row] => Ok(row.clone()),
        _ => Err(format!("expected one wake mail row, got {:?}", rows.rows).into()),
    }
}

async fn fired_wake_message(
    fixture: &impl ApprovalLinkFixture,
    wake_id: &WakeId,
) -> Result<MessageId> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT message_id FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?",
            args: vec![text(wake_id.as_str())],
        })
        .await?;
    match rows.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Text(id)] => Ok(id.parse()?),
            _ => Err("the wake message id is not text".into()),
        },
        _ => Err(format!("the wake fired {} messages", rows.rows.len()).into()),
    }
}

async fn delivery_deadline(
    fixture: &impl ApprovalLinkFixture,
    message_id: &MessageId,
) -> Result<i64> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT delivery_window_ends_at FROM mail_messages WHERE message_id=?",
            args: vec![text(message_id.as_str())],
        })
        .await?;
    match rows.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Text(deadline)] => Ok(deadline
                .parse::<chrono::DateTime<chrono::Utc>>()?
                .timestamp()),
            _ => Err("a fired wake must store its delivery deadline".into()),
        },
        _ => Err("missing fired wake".into()),
    }
}

fn queued_row() -> Result<Vec<SqlValue>> {
    Ok(vec![text("queued"), SqlValue::Null, count(1)?])
}

fn utc(seconds: i64) -> Result<chrono::DateTime<chrono::Utc>> {
    Ok(chrono::DateTime::from_timestamp(seconds, 0).ok_or("fixture UTC")?)
}

fn count(value: i64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(value.try_into()?))
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}
