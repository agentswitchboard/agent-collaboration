//! A session sets and waits on its own S4a wake over the machine link (wakes/DEL-02
//! Slice 2e-1). Each call carries the session's central id and secret and names no caller:
//! Central acts as the session the secret proves. The write arms the host's own alarm, that
//! alarm fires the wake onto the session's socket, the Router's receipts settle the delivery,
//! and the first-fire wait answers where the wake stands. Both production hosts run this
//! journey through their own fixture.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, heartbeat, receive_frame},
    session_link_scenarios::{answer, call, register_session},
};
use central_link_protocol::{
    DataFrame, DeliveryMessage, LinkCallRefusal, LinkFrame, ReceiptKind, ReceiptResult,
    TypedCallResult,
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc, WakeSessionCall},
};
use fleet_identity_protocol::{OrganizationId, SessionSecret};
use reqwest_websocket::{CloseCode, WebSocket};
use serde_json::{Value, json};
use std::future::Future;
use workspace_ids::{CentralSessionId, MessageId, SessionRef, WakeId};
use workspace_model::{
    ResolvedSender,
    central_mail::{MessageBody, MessageDelivery},
    s4a_wake_wire::{
        FirstFireAnswer, FirstFireReply, FirstFireResult, WakeAnswer, WakeDeliveryState, WakeResult,
    },
};

const AGENT: &str = "s4a-wake-rpc-session";
const WAKE_TEXT: &str = "wake for the session rpc journey";
const FIVE_MINUTES: i64 = 300;

/// A host fixture that can show the platform alarm it has armed.
pub trait ArmedAlarmFixture: ApprovalLinkFixture {
    /// The armed alarm in Unix milliseconds, or `None` when none is armed.
    fn armed_alarm_millis(&self) -> impl Future<Output = Result<Option<i64>>>;

    /// Clears the armed alarm, as a platform that lost it would: only a later publication arms
    /// it again.
    fn drop_armed_alarm(&self) -> impl Future<Output = Result<()>>;
}

/// The registered session the journey calls as.
struct Caller {
    organization: OrganizationId,
    session_id: CentralSessionId,
    secret: SessionSecret,
    address: SessionRef,
}

impl Caller {
    fn call<Input>(&self, input: Input) -> WakeSessionCall<SessionSecret, Input> {
        WakeSessionCall {
            session_id: self.session_id.clone(),
            secret: self.secret.clone(),
            input,
        }
    }

    async fn command(&self, socket: &mut WebSocket, operation: Value) -> Result<WakeAnswer> {
        let input = serde_json::from_value(operation)?;
        let reply = call::<WakeCommandRpc>(socket, &self.organization, self.call(input)).await?;
        match answer::<WakeCommandRpc>(reply, &self.organization)?.result {
            WakeResult::Answered(answer) => Ok(answer),
            WakeResult::Failed(error) => {
                Err(format!("the wake operation failed: {error:?}").into())
            }
        }
    }

    async fn wait(
        &self,
        socket: &mut WebSocket,
        wake_id: &WakeId,
        after: Option<&str>,
    ) -> Result<FirstFireReply> {
        let input = serde_json::from_value(json!({
            "waitId": "019f0000-0000-7000-8000-00000000e5a1", "wakeId": wake_id, "afterCursor": after,
        }))?;
        let reply =
            call::<WaitWakeFirstFireRpc>(socket, &self.organization, self.call(input)).await?;
        answer::<WaitWakeFirstFireRpc>(reply, &self.organization)
    }
}

/// The journey's session, registered over `socket`, with the secret Central issued it.
async fn registered_caller(
    fixture: &impl ArmedAlarmFixture,
    socket: &mut WebSocket,
) -> Result<Caller> {
    let target = fixture.target()?;
    let (session_id, secret) = register_session(socket, &target.organization_id, AGENT).await?;
    Ok(Caller {
        organization: target.organization_id,
        session_id,
        secret,
        address: SessionRef {
            machine_id: target.machine_id,
            session_id: AGENT.parse()?,
        },
    })
}

/// `operation` sent with a secret Central never issued: proves nothing.
async fn expect_forged_refused(
    caller: &Caller,
    socket: &mut WebSocket,
    operation: Value,
) -> Result<()> {
    let forged = WakeSessionCall {
        secret: SessionSecret::from_bytes(&[0x5a; 32]),
        ..caller.call(serde_json::from_value(operation)?)
    };
    let refused = call::<WakeCommandRpc>(socket, &caller.organization, forged).await?;
    if refused
        != (TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        })
    {
        return Err(format!("a wrong secret was not refused: {refused:?}").into());
    }
    Ok(())
}

/// A write sent with a wrong secret is answered as refused, and the link stays open, whatever
/// `arm` set up on the host once the session registered (an alarm publication armed to fail).
pub async fn a_refused_wake_write_keeps_its_refusal(
    fixture: &impl ArmedAlarmFixture,
    arm: impl AsyncFnOnce() -> Result<()>,
) -> Result<()> {
    let mut socket = fixture.connect_without_capabilities().await?;
    let caller = registered_caller(fixture, &mut socket).await?;
    let due = next_mark_outside_look_ahead(fixture.now_seconds());
    arm().await?;
    expect_forged_refused(&caller, &mut socket, send(&caller.address, due)?).await?;
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// A refused write and every read or wait leave the host's alarm alone: with the alarm
/// cleared while a wake is due, none of them arms it again, so no alarm failure can ever stand
/// in for their answers. An admitted write, even a repeat, publishes it again.
pub async fn refused_and_read_wake_calls_never_publish_the_alarm(
    fixture: &impl ArmedAlarmFixture,
) -> Result<()> {
    let mut socket = fixture.connect_without_capabilities().await?;
    let caller = registered_caller(fixture, &mut socket).await?;
    let due = next_mark_outside_look_ahead(fixture.now_seconds());
    let sent = send(&caller.address, due)?;
    let WakeAnswer::Created { wake_id, .. } = caller.command(&mut socket, sent.clone()).await?
    else {
        return Err("expected a created wake".into());
    };
    fixture.drop_armed_alarm().await?;
    let cleared = fixture.armed_alarm_millis().await?;
    if cleared.is_some() {
        return Err(format!("the fixture did not clear the alarm: {cleared:?}").into());
    }

    let forged_send = send_as(&caller.address, due, "019f0000-0000-7000-8000-00000000e5a9")?;
    expect_forged_refused(&caller, &mut socket, forged_send).await?;
    caller.command(&mut socket, json!({"kind": "list"})).await?;
    let show = json!({"kind": "show", "wakeId": wake_id});
    caller.command(&mut socket, show).await?;
    caller.wait(&mut socket, &wake_id, None).await?;
    let untouched = fixture.armed_alarm_millis().await?;
    if untouched.is_some() {
        return Err(format!("a refused or read call published the alarm: {untouched:?}").into());
    }

    let repeated = caller.command(&mut socket, sent).await?;
    if !matches!(&repeated, WakeAnswer::Created { wake_id: again, .. } if again == &wake_id) {
        return Err(format!("the repeated send did not return its receipt: {repeated:?}").into());
    }
    let armed = fixture.armed_alarm_millis().await?;
    if armed != Some(due * 1000) {
        return Err(format!("the admitted repeat armed {armed:?}, not the due time").into());
    }
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn a_session_sets_its_wake_over_the_link_and_waits_until_it_fires(
    fixture: &impl ArmedAlarmFixture,
) -> Result<()> {
    let mut socket = fixture.connect_without_capabilities().await?;
    let caller = registered_caller(fixture, &mut socket).await?;

    // A wrong secret proves nothing, and the link stays open.
    expect_forged_refused(&caller, &mut socket, json!({"kind": "list"})).await?;
    heartbeat(&mut socket).await?;

    // The session's own send arms the host's alarm at the wake's due time.
    let due = next_mark_outside_look_ahead(fixture.now_seconds());
    let armed_before = fixture.armed_alarm_millis().await?;
    if armed_before == Some(due * 1000) {
        return Err("the alarm was armed at the due time before the wake was sent".into());
    }
    let created = caller
        .command(&mut socket, send(&caller.address, due)?)
        .await?;
    let WakeAnswer::Created { wake_id, .. } = created else {
        return Err(format!("expected a created wake, got {created:?}").into());
    };
    let armed = fixture.armed_alarm_millis().await?;
    if armed != Some(due * 1000) {
        return Err(format!("the send armed {armed:?}, not the wake's due time").into());
    }

    // Before it fires, the wait answers at once with a cursor and echoes the one it was sent.
    let pending = caller
        .wait(&mut socket, &wake_id, Some("obs-start"))
        .await?;
    if pending.after_cursor.as_ref().map(|cursor| cursor.as_str()) != Some("obs-start")
        || !matches!(
            pending.result,
            FirstFireResult::Answered(FirstFireAnswer::TimedOut { .. })
        )
    {
        return Err(format!("expected a timed-out wait before the due time: {pending:?}").into());
    }

    // The host's alarm fires the wake onto the session's socket; the Router takes it into
    // custody, then hands it over.
    let wait = u64::try_from(due - fixture.now_seconds()).map_err(|_| "the wake is overdue")?;
    fixture.advance(wait).await?;
    fixture.observe_due_alarm().await?;
    let (message_id, target_generation) =
        offered_wake_with_generation(&mut socket, &caller.address, &wake_id).await?;
    let arrived_at = utc(fixture.now_seconds())?;
    let custody = crate::wake_delivery_scenarios::settle_with_generation(
        &mut socket,
        &message_id,
        ReceiptKind::Delivered { arrived_at },
        target_generation,
        0xe5a2,
    );
    if custody.await? != ReceiptResult::Recorded {
        return Err("the delivered receipt was not recorded".into());
    }
    let seen = ReceiptKind::Seen {
        completed_at: arrived_at,
    };
    if crate::wake_delivery_scenarios::settle_with_generation(
        &mut socket,
        &message_id,
        seen,
        target_generation,
        0xe5a3,
    )
    .await?
        != ReceiptResult::Recorded
    {
        return Err("the seen receipt was not recorded".into());
    }

    // The session reads its delivery accepted, and its wait answers that the wake fired.
    let listed = caller
        .command(
            &mut socket,
            json!({"kind": "deliveryList", "wakeId": wake_id}),
        )
        .await?;
    let WakeAnswer::DeliveriesListed { deliveries, .. } = listed else {
        return Err(format!("expected the wake's deliveries, got {listed:?}").into());
    };
    let [delivery] = deliveries.as_slice() else {
        return Err(format!("expected one delivery, got {deliveries:?}").into());
    };
    let shown = caller
        .command(
            &mut socket,
            json!({"kind": "deliveryShow", "deliveryId": delivery.delivery_id}),
        )
        .await?;
    let WakeAnswer::DeliveryShown { delivery: shown } = shown else {
        return Err(format!("expected the delivery, got {shown:?}").into());
    };
    if delivery.state != WakeDeliveryState::Accepted || shown.state != WakeDeliveryState::Accepted {
        return Err(format!("the delivery was not accepted: {delivery:?} {shown:?}").into());
    }
    let fired = caller.wait(&mut socket, &wake_id, None).await?;
    if !matches!(
        &fired.result,
        FirstFireResult::Answered(FirstFireAnswer::Fired { due_at, .. }) if due_at.timestamp() == due
    ) {
        return Err(format!("expected the wait to answer fired at {due}: {fired:?}").into());
    }
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// The next five-minute mark outside the Engine's look-ahead, so the wake cannot fire before
/// the journey moves the clock.
pub(crate) fn next_mark_outside_look_ahead(now_seconds: i64) -> i64 {
    let look_ahead = central_engine_model::DueBatchPolicy::DEFAULT
        .look_ahead
        .num_seconds();
    let mut due = (now_seconds / FIVE_MINUTES + 1) * FIVE_MINUTES;
    if due - now_seconds <= look_ahead {
        due += FIVE_MINUTES;
    }
    due
}

pub(crate) fn send(target: &SessionRef, due: i64) -> Result<Value> {
    send_as(target, due, "019f0000-0000-7000-8000-00000000e5a0")
}

/// A one-shot send to `target` at `due` under the operation id `operation_id`.
fn send_as(target: &SessionRef, due: i64, operation_id: &str) -> Result<Value> {
    Ok(json!({
        "kind": "send", "operationId": operation_id, "target": target,
        "timing": {"kind": "at", "at": utc(due)?}, "expiry": {"kind": "none"},
        "text": WAKE_TEXT, "deliveryMode": "auto", "onExisting": "refuse",
    }))
}

/// The next frame is the S4a wake's offer: a Central system message to the session that
/// carries the wake and its delivery mode.
async fn offered_wake_with_generation(
    socket: &mut WebSocket,
    session: &SessionRef,
    wake_id: &WakeId,
) -> Result<(
    MessageId,
    Option<central_link_protocol::AttachmentGeneration>,
)> {
    let frame = receive_frame(socket).await?;
    let LinkFrame::Data(DataFrame::Deliver {
        message,
        sender: ResolvedSender::Central {},
        target_generation,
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
            delivery: Some(MessageDelivery::Auto),
            ..
        } if offered == wake_id && text.as_str() == WAKE_TEXT && &record.target == session => {
            Ok((record.message_id.clone(), *target_generation))
        }
        _ => Err(format!("the offer did not carry the session's wake: {frame:?}").into()),
    }
}

fn utc(seconds: i64) -> Result<chrono::DateTime<chrono::Utc>> {
    Ok(chrono::DateTime::from_timestamp(seconds, 0).ok_or("fixture UTC")?)
}
