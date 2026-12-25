//! S4a wakes over the real Workerd link: the target's Router holds a welcomed socket, the
//! Durable Object's alarm fires the wake and offers it on that socket, and the Router's
//! receipts, sent as frames on the socket, settle the delivery.
use super::super::fixture::{Fixture, MACHINE_ID, send};
use central_link_protocol::{
    DataFrame, DeliveryMessage, LinkFrame, Receipt, ReceiptBatch, ReceiptKind, ReceiptResult,
};
use central_storage::{SqlValue, Statement, StoreFailure};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, receive_frame},
    machine_link_boundary::mail_fixture_correlation,
};
use reqwest_websocket::{CloseCode, WebSocket};
use serde_json::{Value, json};
use workspace_ids::{MessageId, SessionRef, WakeId};
use workspace_model::central_mail::{MessageBody, MessageDelivery, MessageRefusal};
use workspace_model::s4a_wake_wire::{
    WakeActor, WakeAnswer, WakeCommand, WakeCommandReply, WakeResult,
};

const FIVE_MINUTES: i64 = 300;

async fn run(journey: impl AsyncFnOnce(&Fixture) -> Result<()>) -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = journey(&fixture).await;
    fixture.close().await?;
    observed
}

fn target() -> Result<SessionRef> {
    Ok(SessionRef {
        machine_id: MACHINE_ID.parse()?,
        session_id: "s4a-wake-target".to_owned().try_into()?,
    })
}

/// One S4a operation from the target session itself, at the fixture's time.
async fn command(fixture: &Fixture, session: &SessionRef, operation: Value) -> Result<WakeAnswer> {
    let runtime = fixture.runtime();
    let _: bool = runtime
        .control("clock", &(fixture.now_seconds() * 1000))
        .await?;
    let reply: std::result::Result<WakeCommandReply, StoreFailure> = runtime
        .control(
            "s4a-wake-command",
            &WakeCommand {
                caller: WakeActor::Session {
                    session: session.clone(),
                },
                operation: serde_json::from_value(operation)?,
            },
        )
        .await?;
    match reply?.result {
        WakeResult::Answered(answer) => Ok(answer),
        WakeResult::Failed(error) => Err(format!("the wake operation failed: {error:?}").into()),
    }
}

/// A one-shot wake for `session` on the next mark outside the Engine's look-ahead.
async fn send_wake(fixture: &Fixture, session: &SessionRef, key: u32) -> Result<(WakeId, i64)> {
    let now = fixture.now_seconds();
    let look_ahead = central_engine_model::DueBatchPolicy::DEFAULT
        .look_ahead
        .num_seconds();
    let mut due = (now / FIVE_MINUTES + 1) * FIVE_MINUTES;
    if due - now <= look_ahead {
        due += FIVE_MINUTES;
    }
    let due_at = chrono::DateTime::from_timestamp(due, 0).ok_or("fixture UTC")?;
    let answer = command(
        fixture,
        session,
        json!({
            "kind": "send", "operationId": format!("019f0000-0000-7000-8000-00000000{key:04x}"),
            "target": session, "timing": {"kind": "at", "at": due_at},
            "expiry": {"kind": "none"}, "text": "check the build", "deliveryMode": "auto",
            "onExisting": "replace",
        }),
    )
    .await?;
    match answer {
        WakeAnswer::Created { wake_id, .. } => Ok((wake_id, due)),
        other => Err(format!("expected a created wake, got {other:?}").into()),
    }
}

/// Moves the fixture's clock to `at` seconds and runs the alarm that is then due.
async fn alarm_at(fixture: &Fixture, at: i64) -> Result<()> {
    let wait = u64::try_from(at - fixture.now_seconds()).map_err(|_| "the alarm is overdue")?;
    fixture.advance(wait).await?;
    fixture.observe_due_alarm().await
}

/// The next frame is the S4a wake's offer, carrying its wake and delivery mode.
async fn offered(socket: &mut WebSocket, wake_id: &WakeId) -> Result<MessageId> {
    offered_in_mode(socket, wake_id, MessageDelivery::Auto).await
}

async fn offered_in_mode(
    socket: &mut WebSocket,
    wake_id: &WakeId,
    expected: MessageDelivery,
) -> Result<MessageId> {
    let frame = receive_frame(socket).await?;
    let LinkFrame::Data(DataFrame::Deliver { message, .. }) = &frame else {
        return Err(format!("expected a wake offer, got {frame:?}").into());
    };
    let DeliveryMessage::System(record) = message.as_ref() else {
        return Err(format!("a wake must be offered as a system message: {frame:?}").into());
    };
    match &record.body {
        MessageBody::Wake {
            wake_id: offered,
            delivery: Some(mode),
            ..
        } if offered == wake_id && *mode == expected => Ok(record.message_id.clone()),
        _ => Err(format!("the offer did not carry the S4a wake: {frame:?}").into()),
    }
}

/// The Router's receipt for `message_id`, sent on the socket, and Central's answer to it.
async fn receipt(
    socket: &mut WebSocket,
    message_id: &MessageId,
    kind: ReceiptKind,
    key: u32,
) -> Result<ReceiptResult> {
    let correlation = mail_fixture_correlation(key)?;
    send(
        socket,
        &DataFrame::Receipts {
            correlation_id: correlation.clone(),
            receipts: ReceiptBatch::new(vec![Receipt {
                message_id: message_id.clone(),
                kind,
                target_generation: Some(central_link_protocol::AttachmentGeneration::INITIAL),
            }])?,
        },
    )
    .await?;
    loop {
        match receive_frame(socket).await? {
            LinkFrame::Data(DataFrame::ReceiptResults {
                correlation_id,
                results,
            }) if correlation_id == correlation => {
                return match results.as_slice() {
                    [result] => Ok(*result),
                    _ => Err(format!("expected one receipt result, got {results:?}").into()),
                };
            }
            // A live offer for another message may come first.
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => return Err(format!("expected the receipt results, got {other:?}").into()),
        }
    }
}

/// The delivery's state tag and attempt count.
async fn delivery(fixture: &Fixture, wake_id: &WakeId) -> Result<Vec<SqlValue>> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT state, attempt_count FROM automation_wake_deliveries WHERE wake_id=?",
            args: vec![SqlValue::Text(wake_id.to_string())],
        })
        .await?;
    match rows.rows.as_slice() {
        [row] => Ok(row.clone()),
        _ => Err(format!("expected one delivery, got {:?}", rows.rows).into()),
    }
}

fn row(state: &str, attempts: i64) -> Result<Vec<SqlValue>> {
    Ok(vec![
        SqlValue::Text(state.to_owned()),
        SqlValue::Integer(attempts.try_into()?),
    ])
}

/// A connected Router with the target session registered on its socket for mail, and live in
/// Central's session registry under the socket's enrollment, as session registration leaves it.
async fn connected(fixture: &Fixture) -> Result<(WebSocket, SessionRef)> {
    let session = target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    super::super::link_boundary::register_delivery_session(fixture, &mut socket, &session).await?;
    Ok((socket, session))
}

#[tokio::test]
async fn workerd_offers_a_fired_s4a_wake_on_the_live_socket_and_its_hand_over_accepts_it()
-> Result<()> {
    run(async |fixture| {
        let (mut socket, session) = connected(fixture).await?;
        let (wake_id, due) = send_wake(fixture, &session, 0x5a02).await?;
        alarm_at(fixture, due).await?;
        let message = offered(&mut socket, &wake_id).await?;
        let arrived_at = chrono::DateTime::from_timestamp(due, 0).ok_or("fixture UTC")?;
        let held = receipt(
            &mut socket,
            &message,
            ReceiptKind::Delivered { arrived_at },
            0x5a03,
        )
        .await?;
        let held_state = delivery(fixture, &wake_id).await?;
        let seen = receipt(
            &mut socket,
            &message,
            ReceiptKind::Seen {
                completed_at: arrived_at,
            },
            0x5a04,
        )
        .await?;
        if (held, seen) != (ReceiptResult::Recorded, ReceiptResult::Recorded) {
            return Err(format!("the receipts were answered {held:?} and {seen:?}").into());
        }
        if held_state != row("dispatching", 1)?
            || delivery(fixture, &wake_id).await? != row("accepted", 0)?
        {
            return Err("custody must hold the delivery and the hand-over accept it".into());
        }
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn workerd_cannot_queue_ends_only_the_refused_occurrence_without_a_retry() -> Result<()> {
    run(async |fixture| {
        let (mut socket, session) = connected(fixture).await?;
        let ends = chrono::DateTime::from_timestamp(fixture.now_seconds() + 3600, 0).ok_or("fixture UTC")?;
        let WakeAnswer::Created { wake_id, next_due_at, .. } = command(
            fixture, &session, json!({
                "kind": "send", "operationId": "019f0000-0000-7000-8000-000000005e02",
                "target": session, "timing": {"kind": "interval", "seconds": 300},
                "expiry": {"kind": "at", "at": ends}, "text": "check the build",
                "deliveryMode": "queue", "onExisting": "refuse",
            })
        ).await? else { return Err("expected a created wake".into()) };
        let due = next_due_at.timestamp();
        alarm_at(fixture, due).await?;
        let first = offered_in_mode(&mut socket, &wake_id, MessageDelivery::Queue).await?;
        let held = receipt(&mut socket, &first, ReceiptKind::Delivered { arrived_at: next_due_at }, 0x5e03).await?;
        let refused = receipt(&mut socket, &first, ReceiptKind::Refused { reason: MessageRefusal::CannotQueue }, 0x5e04).await?;
        assert_eq!((held, refused), (ReceiptResult::Recorded, ReceiptResult::Recorded));
        assert_eq!(delivery(fixture, &wake_id).await?, row("failed", 0)?);

        // The next occurrence is due on the very mark a retry would use. Reconnect
        // so the ten-minute grant on the original socket cannot expire mid-test.
        socket.close(CloseCode::Normal, None).await?;
        let mut socket = fixture.connect_without_capabilities().await?;
        alarm_at(fixture, due + FIVE_MINUTES).await?;
        let second = offered_in_mode(&mut socket, &wake_id, MessageDelivery::Queue).await?;
        assert_ne!(second, first);
        let stored = fixture.read(Statement {
            sql: "SELECT state, attempt_count, json_extract(state_json,'$.reason'), mail_message_id FROM automation_wake_deliveries WHERE wake_id=? ORDER BY covered_through_at",
            args: vec![SqlValue::Text(wake_id.to_string())],
        }).await?;
        let mut failed = row("failed", 0)?;
        failed.extend([SqlValue::Text("noQueue".into()), SqlValue::Text(first.to_string())]);
        let mut fresh = row("dispatching", 1)?;
        fresh.extend([SqlValue::Null, SqlValue::Text(second.to_string())]);
        assert_eq!(stored.rows, [failed, fresh]);
        let offers = fixture.read(Statement {
            sql: "SELECT message_id FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?",
            args: vec![SqlValue::Text(wake_id.to_string())],
        }).await?;
        assert_eq!(offers.rows.len(), 2, "only one offer per occurrence");
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }).await
}

#[tokio::test]
async fn workerd_retries_a_held_unsteerable_s4a_wake_once_on_a_new_socket_then_retires_it()
-> Result<()> {
    run(async |fixture| {
        let (mut first_socket, session) = connected(fixture).await?;
        let (wake_id, due) = send_wake(fixture, &session, 0x5b02).await?;
        alarm_at(fixture, due).await?;
        let first = offered(&mut first_socket, &wake_id).await?;
        let at = chrono::DateTime::from_timestamp(due, 0).ok_or("fixture UTC")?;
        let cannot_steer = ReceiptKind::Refused {
            reason: MessageRefusal::CannotSteer,
        };
        receipt(
            &mut first_socket,
            &first,
            ReceiptKind::Delivered { arrived_at: at },
            0x5b03,
        )
        .await?;
        let refused = receipt(&mut first_socket, &first, cannot_steer.clone(), 0x5b04).await?;
        let waiting = delivery(fixture, &wake_id).await?;
        // The Router reconnects on a fresh grant before the retry is due at the next mark.
        first_socket.close(CloseCode::Normal, None).await?;
        let mut second_socket = fixture.connect_without_capabilities().await?;
        let retry_at = due + FIVE_MINUTES;
        alarm_at(fixture, retry_at).await?;
        let second = offered(&mut second_socket, &wake_id).await?;
        let retry_held = chrono::DateTime::from_timestamp(retry_at, 0).ok_or("fixture UTC")?;
        receipt(
            &mut second_socket,
            &second,
            ReceiptKind::Delivered {
                arrived_at: retry_held,
            },
            0x5b05,
        )
        .await?;
        let refused_again = receipt(&mut second_socket, &second, cannot_steer, 0x5b06).await?;

        if (refused, refused_again) != (ReceiptResult::Recorded, ReceiptResult::Recorded) {
            return Err(
                format!("held refusals were answered {refused:?}, {refused_again:?}").into(),
            );
        }
        if waiting != row("retryable", 1)? || first == second {
            return Err("attempt 1 must wait for a retry under a new message".into());
        }
        if delivery(fixture, &wake_id).await? != row("retired", 2)? {
            return Err("a second unsteerable refusal must retire the delivery".into());
        }
        second_socket.close(CloseCode::Normal, None).await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn workerd_fails_a_held_s4a_wake_whose_session_no_router_owns_as_gone() -> Result<()> {
    run(async |fixture| {
        let (mut socket, session) = connected(fixture).await?;
        let (wake_id, due) = send_wake(fixture, &session, 0x5d02).await?;
        alarm_at(fixture, due).await?;
        let message = offered(&mut socket, &wake_id).await?;
        let arrived_at = chrono::DateTime::from_timestamp(due, 0).ok_or("fixture UTC")?;
        let held = receipt(
            &mut socket,
            &message,
            ReceiptKind::Delivered { arrived_at },
            0x5d03,
        )
        .await?;
        let unknown = ReceiptKind::Refused {
            reason: MessageRefusal::UnknownSession,
        };
        let refused = receipt(&mut socket, &message, unknown, 0x5d04).await?;

        if (held, refused) != (ReceiptResult::Recorded, ReceiptResult::Recorded) {
            return Err(format!("the receipts were answered {held:?} and {refused:?}").into());
        }
        let stored = fixture
            .read(Statement {
                sql: "SELECT d.state, d.attempt_count, json_extract(d.state_json,'$.reason'), m.state, m.failure_reason FROM automation_wake_deliveries d JOIN mail_messages m ON m.message_id=d.mail_message_id WHERE d.wake_id=?",
                args: vec![SqlValue::Text(wake_id.to_string())],
            })
            .await?;
        let text = |value: &str| SqlValue::Text(value.to_owned());
        let failed = vec![
            text("failed"),
            SqlValue::Integer(0_i64.try_into()?),
            text("sessionGone"),
            text("failed"),
            text("unknownSession"),
        ];
        if stored.rows != [failed] {
            return Err(format!("a gone session must fail the delivery: {:?}", stored.rows).into());
        }
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn workerd_leaves_an_unanswered_s4a_offer_uncertain_after_its_24_hour_window() -> Result<()> {
    run(async |fixture| {
        let (mut socket, session) = connected(fixture).await?;
        let (wake_id, due) = send_wake(fixture, &session, 0x5c02).await?;
        alarm_at(fixture, due).await?;
        let message = offered(&mut socket, &wake_id).await?;
        socket.close(CloseCode::Normal, None).await?;

        alarm_at(fixture, due + 24 * 60 * 60).await?;

        let mail = fixture
            .read(Statement {
                sql: "SELECT state, failure_reason FROM mail_messages WHERE message_id=?",
                args: vec![SqlValue::Text(message.to_string())],
            })
            .await?;
        let expired = vec![
            SqlValue::Text("cancelled".to_owned()),
            SqlValue::Text("expired24Hours".to_owned()),
        ];
        if mail.rows != [expired] || delivery(fixture, &wake_id).await? != row("uncertain", 1)? {
            return Err("an expired S4a offer must leave its delivery uncertain".into());
        }
        Ok(())
    })
    .await
}
