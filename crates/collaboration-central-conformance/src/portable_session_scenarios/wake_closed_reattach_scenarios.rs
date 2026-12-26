//! Shared Central conformance proof for T-0188 section F: a wake's last word (`Seen`, `Refused`,
//! `NotKnown`) counts when its session is closed (same attachment) and ends the delivery as
//! uncertain when the session was attached again under a higher generation or new enrollment,
//! while keeping D111 `NoSuchMessage` refusals for other machines, stale `Delivered`, direct
//! messages, and notices.
use super::super::{
    BoundSession, MACHINE_B, PortableSessionFixture, Result, WebSocket,
    advance_keeping_links_alive, call_central, install_owner_and_member_floors,
    owner_with_fresh_2fa, queue_direct_mail_id, reattach_and_bind, receive_delivery, receive_frame,
    register_ordinary, send_machine_frame, text, utc, uuid_key,
};
use super::{seed_notices, write_rows};
use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, DataFrame, LinkFrame, Receipt, ReceiptBatch, ReceiptKind,
    ReceiptResult, TypedCallResult,
    session_lifecycle_rpc::{CloseSessionRpc, ReopenSessionRpc},
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use central_storage::Statement;
use fleet_identity_protocol::{
    CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget, ReopenFleetSession,
    ReopenFleetSessionReply, ReopenSessionTarget, SessionCloseCaller,
};
use workspace_ids::{MessageId, WakeId};
use workspace_model::{
    Timestamp,
    central_mail::MessageRefusal,
    s4a_wake_wire::{WakeAnswer, WakeResult},
};

fn receipt(
    id: MessageId,
    kind: ReceiptKind,
    target_generation: Option<AttachmentGeneration>,
) -> Receipt {
    Receipt {
        message_id: id,
        kind,
        target_generation,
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

async fn wake_send(
    fixture: &impl PortableSessionFixture,
    socket: &mut WebSocket,
    target: &BoundSession,
    expiry_secs: i64,
    label: &str,
    key: u32,
) -> Result<WakeId> {
    let request = WakeSessionCall {
        session_id: target.central_session_id.clone(),
        secret: target.secret.clone(),
        input: serde_json::from_value(serde_json::json!({
            "kind": "send",
            "operationId": uuid_key(key),
            "target": target.address,
            "timing": {"kind": "interval", "seconds": 300},
            "expiry": {"kind": "at", "at": utc(expiry_secs)?},
            "text": label,
            "deliveryMode": "auto",
            "onExisting": "refuse"
        }))?,
    };
    let TypedCallResult::Answered { reply } =
        call_central::<WakeCommandRpc>(socket, fixture.organization_id()?, request, key + 1)
            .await?
    else {
        return Err("wake request was not answered".into());
    };
    let response = WakeCommandRpc::take_reply(reply).ok_or("expected wake reply")?;
    match response.body.result {
        WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) => Ok(wake_id),
        other @ (WakeResult::Answered(_) | WakeResult::Failed(_)) => {
            Err(format!("expected Created wake reply, got {other:?}").into())
        }
    }
}

async fn close_session(
    fixture: &impl PortableSessionFixture,
    socket: &mut WebSocket,
    session: &BoundSession,
    key: u32,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let reply = call_central::<CloseSessionRpc>(
        socket,
        org.clone(),
        CloseFleetSession {
            target: CloseSessionTarget::CentralId {
                session_id: session.central_session_id.clone(),
                attachment_generation: session.generation,
            },
            caller: SessionCloseCaller::RouterOperator {},
        },
        key,
    )
    .await?;
    let CloseFleetSessionReply::Closed { .. } =
        crate::session_link_scenarios::answer::<CloseSessionRpc>(reply, &org)?
    else {
        return Err("expected Closed reply".into());
    };
    Ok(())
}

async fn reopen_session(
    fixture: &impl PortableSessionFixture,
    socket: &mut WebSocket,
    session: &BoundSession,
    key: u32,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let reply = call_central::<ReopenSessionRpc>(
        socket,
        org.clone(),
        ReopenFleetSession {
            target: ReopenSessionTarget::CentralId {
                session_id: session.central_session_id.clone(),
                attachment_generation: session.generation,
            },
            caller: SessionCloseCaller::RouterOperator {},
        },
        key,
    )
    .await?;
    let ReopenFleetSessionReply::Reopened { .. } =
        crate::session_link_scenarios::answer::<ReopenSessionRpc>(reply, &org)?
    else {
        return Err("expected Reopened reply".into());
    };
    Ok(())
}

async fn mail_state(fixture: &impl PortableSessionFixture, id: &MessageId) -> Result<String> {
    let mut rows = fixture
        .read(Statement {
            sql: "SELECT state FROM mail_messages WHERE message_id=?",
            args: vec![text(id.as_str())],
        })
        .await?
        .rows;
    let row = rows.pop().ok_or("missing mail row")?;
    match row.first() {
        Some(central_storage::SqlValue::Text(s)) => Ok(s.clone()),
        other => Err(format!("unexpected mail state {other:?}").into()),
    }
}

async fn delivery_states(
    fixture: &impl PortableSessionFixture,
    wake_id: &WakeId,
) -> Result<Vec<String>> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT state FROM automation_wake_deliveries WHERE wake_id=?1 ORDER BY delivery_id",
            args: vec![text(wake_id.as_str())],
        })
        .await?
        .rows;
    rows.into_iter()
        .map(|row| match row.first() {
            Some(central_storage::SqlValue::Text(s)) => Ok(s.clone()),
            other => Err(format!("unexpected delivery state {other:?}").into()),
        })
        .collect()
}

pub async fn wake_last_word_across_close_enrollment_and_generation(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    use ReceiptResult::{AlreadySettled, NoSuchMessage, NotApplicable, Recorded};

    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf801), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;

    let s_seen = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "s-seen", 0xf810).await?;
    let s_refused =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "s-refused", 0xf812).await?;
    let s_not_known =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "s-notknown", 0xf814).await?;
    let s_reattach =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "s-reattach", 0xf816).await?;
    let s_reenroll =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "s-reenroll", 0xf818).await?;
    let sender = register_ordinary(&mut sock_b, &org, &ws, &machine_b, "sender", 0xf81a).await?;

    // Seed a direct message and a notice for s_seen before closing it (to verify existing
    // D111 / #715 direct and notice rules stay intact), plus a direct message for s_reattach.
    let now = utc(fixture.now_seconds())?;
    let closed_dm_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &s_seen.address,
        "direct before close",
        now,
        0xf820,
    )
    .await?;
    let (dm_msg, _) = receive_delivery(&mut sock_a).await?;
    assert_eq!(dm_msg.message_id(), &closed_dm_id);

    let reattach_dm_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &s_reattach.address,
        "direct before reattach",
        now,
        0xf822,
    )
    .await?;
    let (dm_reattach_msg, _) = receive_delivery(&mut sock_a).await?;
    assert_eq!(dm_reattach_msg.message_id(), &reattach_dm_id);

    seed_notices(fixture, &s_seen, 10, 1, true).await?;
    let closed_notice_id: MessageId = uuid_key(10).parse()?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET state='delivered' WHERE message_id=?1",
        vec![text(closed_notice_id.as_str())],
        1,
    )
    .await?;

    let first_due = (fixture.now_seconds().div_euclid(300) + 2) * 300;
    let expiry = first_due + 3600;
    let wake_seen_id = wake_send(fixture, &mut sock_a, &s_seen, expiry, "w-seen", 0xf830).await?;
    let wake_refused_id = wake_send(
        fixture,
        &mut sock_a,
        &s_refused,
        expiry,
        "w-refused",
        0xf832,
    )
    .await?;
    let wake_not_known_id = wake_send(
        fixture,
        &mut sock_a,
        &s_not_known,
        expiry,
        "w-notknown",
        0xf834,
    )
    .await?;
    let wake_reattach_id = wake_send(
        fixture,
        &mut sock_a,
        &s_reattach,
        expiry,
        "w-reattach",
        0xf836,
    )
    .await?;
    let wake_reenroll_id = wake_send(
        fixture,
        &mut sock_a,
        &s_reenroll,
        expiry,
        "w-reenroll",
        0xf838,
    )
    .await?;

    advance_keeping_links_alive(
        fixture,
        first_due,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let fired_now: Timestamp = utc(fixture.now_seconds())?;

    let mut msg_by_session = std::collections::BTreeMap::new();
    for _ in 0..5 {
        let (msg, generation) = receive_delivery(&mut sock_a).await?;
        assert_eq!(generation, Some(AttachmentGeneration::INITIAL));
        let target_session = msg.target().session_id.as_str().to_owned();
        msg_by_session.insert(target_session, msg.message_id().clone());
    }
    let m_seen = msg_by_session
        .remove("s-seen")
        .ok_or("missing s-seen wake")?;
    let m_refused = msg_by_session
        .remove("s-refused")
        .ok_or("missing s-refused wake")?;
    let m_not_known = msg_by_session
        .remove("s-notknown")
        .ok_or("missing s-notknown wake")?;
    let m_reattach = msg_by_session
        .remove("s-reattach")
        .ok_or("missing s-reattach wake")?;
    let m_reenroll = msg_by_session
        .remove("s-reenroll")
        .ok_or("missing s-reenroll wake")?;

    // Confirm Delivered for all five wakes and the two direct messages.
    assert_eq!(
        submit(
            &mut sock_a,
            vec![
                receipt(
                    m_seen.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_refused.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_not_known.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_reattach.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_reenroll.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    closed_dm_id.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    reattach_dm_id.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
            ],
            0xf840,
        )
        .await?,
        [
            Recorded, Recorded, Recorded, Recorded, Recorded, Recorded, Recorded
        ]
    );

    // Negative control: another machine (machine_b) sending any wake last word stays NoSuchMessage.
    assert_eq!(
        submit(
            &mut sock_b,
            vec![
                receipt(
                    m_seen.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_refused.clone(),
                    ReceiptKind::Refused {
                        reason: MessageRefusal::CannotSteer,
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_not_known.clone(),
                    ReceiptKind::NotKnown {},
                    Some(AttachmentGeneration::INITIAL),
                ),
            ],
            0xf842,
        )
        .await?,
        [NoSuchMessage, NoSuchMessage, NoSuchMessage]
    );

    // --- Part 1: Close s_seen, s_refused, s_not_known; send each of the three last words ---
    close_session(fixture, &mut sock_a, &s_seen, 0xf850).await?;
    close_session(fixture, &mut sock_a, &s_refused, 0xf852).await?;
    close_session(fixture, &mut sock_a, &s_not_known, 0xf854).await?;

    assert_eq!(
        submit(
            &mut sock_a,
            vec![
                receipt(
                    m_seen.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_refused.clone(),
                    ReceiptKind::Refused {
                        reason: MessageRefusal::CannotSteer,
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_not_known.clone(),
                    ReceiptKind::NotKnown {},
                    Some(AttachmentGeneration::INITIAL),
                ),
                // Direct message Seen on closed session stays Recorded (#715), notice Seen stays NoSuchMessage.
                receipt(
                    closed_dm_id.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    closed_notice_id.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
            ],
            0xf856,
        )
        .await?,
        [Recorded, Recorded, Recorded, Recorded, NoSuchMessage]
    );
    assert_eq!(mail_state(fixture, &m_seen).await?, "seen");
    assert_eq!(mail_state(fixture, &m_refused).await?, "failed");
    assert_eq!(mail_state(fixture, &m_not_known).await?, "delivered");
    assert_eq!(delivery_states(fixture, &wake_seen_id).await?, ["accepted"]);
    assert_eq!(
        delivery_states(fixture, &wake_refused_id).await?,
        ["retryable"]
    );
    assert_eq!(
        delivery_states(fixture, &wake_not_known_id).await?,
        ["uncertain"]
    );

    // Reopen the three closed sessions.
    reopen_session(fixture, &mut sock_a, &s_seen, 0xf860).await?;
    reopen_session(fixture, &mut sock_a, &s_refused, 0xf862).await?;
    reopen_session(fixture, &mut sock_a, &s_not_known, 0xf864).await?;

    // --- Part 2: Higher attachment generation on machine_a (g1 -> g2 -> g3) ---
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await
        .map_err(|e| format!("part 2 connect_person: {e}"))?;
    let s_reattach_b = reattach_and_bind(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_reattach,
        &machine_b,
        "s-reattach-b",
        0xf870,
    )
    .await?;
    let s_reattach_g3 = reattach_and_bind(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_reattach_b,
        &machine_a,
        "s-reattach",
        0xf874,
    )
    .await?;
    assert!(s_reattach_g3.generation > AttachmentGeneration::INITIAL);

    // Seed a queued wake for s_reattach to confirm stale Delivered stays NoSuchMessage and
    // stale NotKnown on a queued wake stays NotApplicable.
    seed_notices(fixture, &s_reattach_g3, 11, 1, true).await?;
    let queued_gen1_wake: MessageId = uuid_key(11).parse()?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET message_kind='wake',body=?1,source_change_id=NULL,recipient_actor=NULL,source_workspace_id=NULL,source_thread_id=NULL WHERE message_id=?2",
        vec![
            text(&serde_json::json!({"kind":"wake","wakeId":uuid_key(0xf87f),"text":"queued"}).to_string()),
            text(queued_gen1_wake.as_str()),
        ],
        1,
    )
    .await?;

    // Stale gen-1 receipts against gen-3 session on same machine:
    // - Delivered on queued wake -> NoSuchMessage
    // - Seen on direct message -> NoSuchMessage
    // - Seen on queued wake -> NotApplicable (still queued)
    // - Seen on delivered wake -> Recorded, ends delivery as uncertain (mail row stays delivered),
    //   repeat -> AlreadySettled
    assert_eq!(
        submit(
            &mut sock_a,
            vec![
                receipt(
                    queued_gen1_wake.clone(),
                    ReceiptKind::Delivered {
                        arrived_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    reattach_dm_id.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    queued_gen1_wake.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_reattach.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_reattach.clone(),
                    ReceiptKind::Seen {
                        completed_at: fired_now
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
            ],
            0xf878,
        )
        .await?,
        [
            NoSuchMessage,
            NoSuchMessage,
            NotApplicable,
            Recorded,
            AlreadySettled,
        ]
    );
    assert_eq!(mail_state(fixture, &m_reattach).await?, "delivered");
    assert_eq!(
        delivery_states(fixture, &wake_reattach_id).await?,
        ["uncertain"]
    );
    // Cancel the synthetic queued_gen1_wake so Part 3 reattaching s_reattach only delivers the
    // real repeating wakes at second_due.
    write_rows(
        fixture,
        "UPDATE mail_messages SET state='cancelled' WHERE message_id=?1",
        vec![text(queued_gen1_wake.as_str())],
        1,
    )
    .await?;

    // --- Part 3: New enrollment on machine_a (supersede_machine) ---
    drop(sock_a);
    drop(owner_sock);
    let machine_a2 = fixture
        .supersede_machine(machine_a.machine_id.as_str(), &uuid_key(0xf880))
        .await?;
    let mut sock_a2 = fixture.connect_machine(&machine_a2.bearer, &[]).await?;
    // Drain the re-offered queued wake (queued_gen1_wake) if pushed on reconnect? No, s_reattach
    // detached on supersede_machine so nothing is pushed until reattach.
    let mut owner_sock_2 = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await
        .map_err(|e| format!("part 3 connect_person: {e}"))?;

    // Reattach all five sessions onto machine_a2 so the next due time can deliver to all of them.
    let _s_seen_a2 = reattach_and_bind(
        fixture,
        &mut owner_sock_2,
        &mut sock_a2,
        &s_seen,
        &machine_a2,
        "s-seen",
        0xf882,
    )
    .await?;
    let _s_refused_a2 = reattach_and_bind(
        fixture,
        &mut owner_sock_2,
        &mut sock_a2,
        &s_refused,
        &machine_a2,
        "s-refused",
        0xf886,
    )
    .await?;
    let _s_not_known_a2 = reattach_and_bind(
        fixture,
        &mut owner_sock_2,
        &mut sock_a2,
        &s_not_known,
        &machine_a2,
        "s-notknown",
        0xf88a,
    )
    .await?;
    let _s_reattach_a2 = reattach_and_bind(
        fixture,
        &mut owner_sock_2,
        &mut sock_a2,
        &s_reattach_g3,
        &machine_a2,
        "s-reattach",
        0xf88e,
    )
    .await?;
    let _s_reenroll_a2 = reattach_and_bind(
        fixture,
        &mut owner_sock_2,
        &mut sock_a2,
        &s_reenroll,
        &machine_a2,
        "s-reenroll",
        0xf892,
    )
    .await?;

    // New enrollment on the same machine sends Refused for m_reenroll -> Recorded (ends as
    // uncertain, mail row stays delivered), repeat -> AlreadySettled.
    assert_eq!(
        submit(
            &mut sock_a2,
            vec![
                receipt(
                    m_reenroll.clone(),
                    ReceiptKind::Refused {
                        reason: MessageRefusal::CannotSteer,
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
                receipt(
                    m_reenroll.clone(),
                    ReceiptKind::Refused {
                        reason: MessageRefusal::CannotSteer,
                    },
                    Some(AttachmentGeneration::INITIAL),
                ),
            ],
            0xf896,
        )
        .await?,
        [Recorded, AlreadySettled]
    );
    assert_eq!(mail_state(fixture, &m_reenroll).await?, "delivered");
    assert_eq!(
        delivery_states(fixture, &wake_reenroll_id).await?,
        ["uncertain"]
    );

    // --- Advance to second_due: ALL FIVE repeating wakes fire / retry cleanly! ---
    let second_due = first_due + 300;
    advance_keeping_links_alive(
        fixture,
        second_due,
        &mut [(&machine_a2, &mut sock_a2), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;

    let mut second_wave = std::collections::BTreeSet::new();
    for _ in 0..5 {
        let (msg, _) = receive_delivery(&mut sock_a2).await?;
        second_wave.insert(msg.target().session_id.as_str().to_owned());
    }
    let expected_sessions: std::collections::BTreeSet<String> = [
        "s-seen",
        "s-refused",
        "s-notknown",
        "s-reattach",
        "s-reenroll",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(second_wave, expected_sessions);
    Ok(())
}
