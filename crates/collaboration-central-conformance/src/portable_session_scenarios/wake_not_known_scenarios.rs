//! Shared Central conformance proof for `ReceiptKind::NotKnown {}` and repeating wakes
//! carrying on past an uncertain delivery (T-0188 sections C and D), run against both
//! Tokio and Cloudflare Workers (`workerd`).
use super::super::{
    BoundSession, MACHINE_B, Result, WebSocket, advance_keeping_links_alive, call_central,
    queue_direct_mail_id, receive_delivery, receive_frame, register_ordinary, send_machine_frame,
    text, utc, uuid_key,
};
use super::receipts::ReceiptFixture;
use super::{recipient, seed_notices, write_rows};
use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, DataFrame, LinkFrame, Receipt, ReceiptBatch, ReceiptKind,
    ReceiptResult, TypedCallResult,
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use central_storage::Statement;
use workspace_ids::{MessageId, WakeId};
use workspace_model::{
    Timestamp,
    central_mail::MessageRefusal,
    s4a_wake_wire::{DeliveryEvidence, WakeAnswer, WakeDeliveryState, WakeResult},
};

fn receipt(id: MessageId, kind: ReceiptKind) -> Receipt {
    Receipt {
        message_id: id,
        kind,
        target_generation: Some(AttachmentGeneration::INITIAL),
    }
}

async fn submit(
    socket: &mut WebSocket,
    items: Vec<Receipt>,
    key: u32,
) -> Result<Vec<ReceiptResult>> {
    let correlation = uuid_key(key).parse::<central_link_protocol::CorrelationId>()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::Receipts {
            correlation_id: correlation.clone(),
            receipts: ReceiptBatch::new(items)?,
        }),
    )
    .await?;
    let LinkFrame::Data(DataFrame::ReceiptResults {
        correlation_id,
        results,
    }) = receive_frame(socket).await?
    else {
        return Err("receipt results missing".into());
    };
    assert_eq!(correlation_id, correlation);
    Ok(results)
}

async fn mail_state(
    fixture: &impl ReceiptFixture,
    id: &MessageId,
) -> Result<(String, Option<String>)> {
    let mut rows = fixture
        .read(Statement {
            sql: "SELECT state, failure_reason FROM mail_messages WHERE message_id=?",
            args: vec![text(id.as_str())],
        })
        .await?
        .rows;
    let row = rows.pop().ok_or("missing mail row")?;
    let state = match row.first() {
        Some(central_storage::SqlValue::Text(s)) => s.clone(),
        other => return Err(format!("unexpected mail state {other:?}").into()),
    };
    let reason = match row.get(1) {
        Some(central_storage::SqlValue::Text(s)) => Some(s.clone()),
        Some(central_storage::SqlValue::Null) => None,
        other => return Err(format!("unexpected failure_reason {other:?}").into()),
    };
    Ok((state, reason))
}

async fn wake_call(
    fixture: &impl ReceiptFixture,
    socket: &mut WebSocket,
    target: &BoundSession,
    input: serde_json::Value,
    key: u32,
) -> Result<WakeAnswer> {
    let request = WakeSessionCall {
        session_id: target.central_session_id.clone(),
        secret: target.secret.clone(),
        input: serde_json::from_value(input)?,
    };
    let TypedCallResult::Answered { reply } =
        call_central::<WakeCommandRpc>(socket, fixture.organization_id()?, request, key).await?
    else {
        return Err("wake request was not answered".into());
    };
    let response = WakeCommandRpc::take_reply(reply).ok_or("expected wake reply")?;
    match response.body.result {
        WakeResult::Answered(answer) => Ok(answer),
        WakeResult::Failed(refusal) => {
            Err(format!("expected answered wake reply, got {refusal:?}").into())
        }
    }
}

pub async fn wake_not_known_and_repeating_carry_on(
    fixture: &mut impl ReceiptFixture,
) -> Result<()> {
    use ReceiptResult::{AlreadySettled, NotApplicable, Recorded};

    let target = recipient(fixture).await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf701), true)
        .await?;
    let mut sender_socket = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let sender = register_ordinary(
        &mut sender_socket,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &machine_b,
        "sender",
        0xf702,
    )
    .await?;

    let now = utc(fixture.now_seconds())?;
    let direct_id = queue_direct_mail_id(
        &mut sender_socket,
        &sender,
        &target.address,
        "direct for notKnown",
        now,
        0x14001,
    )
    .await?;
    let (direct_msg, generation) = receive_delivery(&mut socket).await?;
    assert_eq!(direct_msg.message_id(), &direct_id);
    assert_eq!(generation, Some(target.generation));

    // Seed a notice (1), a legacy timer wake (2), and three wakes settled at each known end
    // (seen: 3, refused: 4, cancelled/expired: 5).
    seed_notices(fixture, &target, 1, 5, true).await?;
    for (id, label) in [(2, "timer"), (3, "seen"), (4, "refused"), (5, "cancelled")] {
        write_rows(
            fixture,
            "UPDATE mail_messages SET message_kind='wake',body=?1,source_change_id=NULL,recipient_actor=NULL,source_workspace_id=NULL,source_thread_id=NULL WHERE message_id=?2",
            vec![
                text(&serde_json::json!({"kind":"wake","wakeId":uuid_key(0xb100 + id),"text":label}).to_string()),
                text(&uuid_key(id)),
            ],
            1,
        )
        .await?;
    }
    let notice_id: MessageId = uuid_key(1).parse()?;
    let timer_wake_id: MessageId = uuid_key(2).parse()?;
    let seen_wake_id: MessageId = uuid_key(3).parse()?;
    let refused_wake_id: MessageId = uuid_key(4).parse()?;
    let cancelled_wake_id: MessageId = uuid_key(5).parse()?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET state='cancelled', failure_reason='expired24Hours' WHERE message_id=?1",
        vec![text(cancelled_wake_id.as_str())],
        1,
    )
    .await?;

    // Settle the known-end wakes (`seen` and `refused`) and deliver the legacy timer wake.
    assert_eq!(
        submit(
            &mut socket,
            vec![
                receipt(
                    timer_wake_id.clone(),
                    ReceiptKind::Delivered { arrived_at: now }
                ),
                receipt(
                    seen_wake_id.clone(),
                    ReceiptKind::Seen { completed_at: now }
                ),
                receipt(
                    refused_wake_id.clone(),
                    ReceiptKind::Refused {
                        reason: MessageRefusal::UnknownSession,
                    },
                ),
            ],
            0xd401,
        )
        .await?,
        [Recorded, Recorded, Recorded]
    );

    // Create a repeating S4a wake (every 5 min) and fire its first occurrence.
    let first_due = (fixture.now_seconds().div_euclid(300) + 2) * 300;
    let expiry = first_due + 3600;
    let WakeAnswer::Created { wake_id, .. } = wake_call(
        fixture,
        &mut socket,
        &target,
        serde_json::json!({
            "kind": "send",
            "operationId": uuid_key(0xd410),
            "target": target.address,
            "timing": {"kind": "interval", "seconds": 300},
            "expiry": {"kind": "at", "at": utc(expiry)?},
            "text": "repeating wake notKnown",
            "deliveryMode": "auto",
            "onExisting": "refuse"
        }),
        0xd411,
    )
    .await?
    else {
        return Err("expected Created wake answer".into());
    };
    let machine_a = fixture.machine_a()?;
    advance_keeping_links_alive(fixture, first_due, &mut [(&machine_a, &mut socket)]).await?;
    fixture.observe_due_alarm().await?;
    let fired_now: Timestamp = utc(fixture.now_seconds())?;
    let (wake_msg_1, generation) = receive_delivery(&mut socket).await?;
    assert_eq!(generation, Some(target.generation));
    let wake_msg_1_id = wake_msg_1.message_id().clone();

    // 1. NotKnown against direct (claim retained), notice, queued wake, legacy timer wake,
    //    and each known end (seen, refused, cancelled).
    fixture.arm_claim(direct_id.clone()).await?;
    assert_eq!(
        submit(
            &mut socket,
            vec![
                receipt(direct_id.clone(), ReceiptKind::NotKnown {}),
                receipt(notice_id.clone(), ReceiptKind::NotKnown {}),
                receipt(wake_msg_1_id.clone(), ReceiptKind::NotKnown {}),
                receipt(timer_wake_id.clone(), ReceiptKind::NotKnown {}),
                receipt(seen_wake_id.clone(), ReceiptKind::NotKnown {}),
                receipt(refused_wake_id.clone(), ReceiptKind::NotKnown {}),
                receipt(cancelled_wake_id.clone(), ReceiptKind::NotKnown {}),
            ],
            0xd412,
        )
        .await?,
        [
            NotApplicable,
            NotApplicable,
            NotApplicable,
            NotApplicable,
            AlreadySettled,
            AlreadySettled,
            AlreadySettled,
        ]
    );
    assert!(fixture.retained().await?);
    assert_eq!(
        mail_state(fixture, &direct_id).await?,
        ("queued".into(), None)
    );
    assert_eq!(
        mail_state(fixture, &notice_id).await?,
        ("queued".into(), None)
    );
    assert_eq!(
        mail_state(fixture, &wake_msg_1_id).await?,
        ("queued".into(), None)
    );
    assert_eq!(
        mail_state(fixture, &seen_wake_id).await?,
        ("seen".into(), None)
    );
    assert_eq!(
        mail_state(fixture, &refused_wake_id).await?,
        ("failed".into(), Some("unknownSession".into()))
    );
    assert_eq!(
        mail_state(fixture, &cancelled_wake_id).await?,
        ("cancelled".into(), Some("expired24Hours".into()))
    );

    // 2. Deliver the wake, then report NotKnown: moves delivery to uncertain at once,
    //    leaves mail row as delivered, repeat returns AlreadySettled.
    assert_eq!(
        submit(
            &mut socket,
            vec![receipt(
                wake_msg_1_id.clone(),
                ReceiptKind::Delivered {
                    arrived_at: fired_now,
                },
            )],
            0xd413,
        )
        .await?,
        [Recorded]
    );
    assert_eq!(
        submit(
            &mut socket,
            vec![
                receipt(wake_msg_1_id.clone(), ReceiptKind::NotKnown {}),
                receipt(wake_msg_1_id.clone(), ReceiptKind::NotKnown {}),
            ],
            0xd414,
        )
        .await?,
        [Recorded, AlreadySettled]
    );
    assert_eq!(
        mail_state(fixture, &wake_msg_1_id).await?,
        ("delivered".into(), None)
    );
    let first_rows = fixture
        .read(Statement {
            sql: "SELECT delivery_id, state FROM automation_wake_deliveries WHERE wake_id=?1",
            args: vec![text(wake_id.as_str())],
        })
        .await?
        .rows;
    let [first_row] = first_rows.as_slice() else {
        return Err(format!("expected 1 wake delivery row, got {first_rows:?}").into());
    };
    let delivery_1_id = match first_row.first() {
        Some(central_storage::SqlValue::Text(id)) => id.clone(),
        other => return Err(format!("unexpected delivery_id {other:?}").into()),
    };
    assert_eq!(first_row.get(1), Some(&text("uncertain")));

    // 3. Reopen the store (restart) and repeat NotKnown: still AlreadySettled.
    drop(socket);
    drop(sender_socket);
    fixture.reopen_store().await?;
    let mut socket = fixture
        .connect_machine(&fixture.machine_a()?.bearer, &[])
        .await?;
    // Reconnect re-offers the queued direct message and notice; drain them first.
    for _ in 0..2 {
        let _ = receive_delivery(&mut socket).await?;
    }
    assert_eq!(
        submit(
            &mut socket,
            vec![receipt(wake_msg_1_id.clone(), ReceiptKind::NotKnown {})],
            0xd415,
        )
        .await?,
        [AlreadySettled]
    );
    assert_eq!(
        mail_state(fixture, &wake_msg_1_id).await?,
        ("delivered".into(), None)
    );

    // 4. Advance to the next due time: repeating wake fires a NEW delivery and message,
    //    and marks the old uncertain delivery discard_on_failure=true.
    let second_due = first_due + 300;
    let machine_a = fixture.machine_a()?;
    advance_keeping_links_alive(fixture, second_due, &mut [(&machine_a, &mut socket)]).await?;
    fixture.observe_due_alarm().await?;
    let (wake_msg_2, generation) = receive_delivery(&mut socket).await?;
    assert_eq!(generation, Some(target.generation));
    let wake_msg_2_id = wake_msg_2.message_id().clone();
    assert_ne!(wake_msg_2_id, wake_msg_1_id);

    let all_deliveries = fixture
        .read(Statement {
            sql: "SELECT delivery_id, state, state_json FROM automation_wake_deliveries WHERE wake_id=?1 ORDER BY delivery_id",
            args: vec![text(wake_id.as_str())],
        })
        .await?
        .rows;
    let [first_delivery, second_delivery] = all_deliveries.as_slice() else {
        return Err(format!("expected 2 wake deliveries, got {all_deliveries:?}").into());
    };
    assert_eq!(first_delivery.first(), Some(&text(&delivery_1_id)));
    assert_eq!(first_delivery.get(1), Some(&text("uncertain")));
    match first_delivery.get(2) {
        Some(central_storage::SqlValue::Text(json)) => {
            assert!(json.contains("\"discardOnFailure\":true"), "{json}");
        }
        other => return Err(format!("unexpected state_json {other:?}").into()),
    }
    assert_eq!(second_delivery.get(1), Some(&text("dispatching")));

    // 5. Late temporary refusal on the old message + reconcile discards the old delivery
    //    without resending it, leaving the new delivery untouched.
    assert_eq!(
        submit(
            &mut socket,
            vec![receipt(
                wake_msg_1_id.clone(),
                ReceiptKind::Refused {
                    reason: MessageRefusal::CannotSteer,
                },
            )],
            0xd416,
        )
        .await?,
        [Recorded]
    );
    let WakeAnswer::DeliveryReconciled(reconciled) = wake_call(
        fixture,
        &mut socket,
        &target,
        serde_json::json!({
            "kind": "deliveryReconcile",
            "operationId": uuid_key(0xd417),
            "deliveryId": delivery_1_id,
        }),
        0xd418,
    )
    .await?
    else {
        return Err("expected DeliveryReconciled answer".into());
    };
    assert_eq!(reconciled.evidence(), &DeliveryEvidence::NotDelivered {});
    assert_eq!(reconciled.state(), WakeDeliveryState::NotDelivered);

    let after_reconcile = fixture
        .read(Statement {
            sql: "SELECT delivery_id, state FROM automation_wake_deliveries WHERE wake_id=?1 ORDER BY delivery_id",
            args: vec![text(wake_id.as_str())],
        })
        .await?
        .rows;
    let [first_after, second_after] = after_reconcile.as_slice() else {
        return Err(
            format!("expected 2 deliveries after reconcile, got {after_reconcile:?}").into(),
        );
    };
    assert_eq!(first_after.get(1), Some(&text("discarded")));
    assert_eq!(second_after.get(1), Some(&text("dispatching")));
    let offer_count = fixture
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_messages WHERE message_kind='wake' AND json_extract(body,'$.wakeId')=?1",
            args: vec![text(wake_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        offer_count,
        [[central_storage::SqlValue::Integer(2_i64.try_into()?)]]
    );
    let _: WakeId = wake_id;
    Ok(())
}
