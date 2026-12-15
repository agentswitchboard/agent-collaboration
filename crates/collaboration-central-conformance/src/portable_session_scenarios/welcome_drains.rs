//! Real continuation and live offer scenarios for both hosts.
use super::super::{
    owner_with_fresh_2fa, queue_direct_mail_id, reattach_and_bind_capturing, send_receipt,
};
use super::{
    MACHINE_B, Result, WelcomeFixture, assert_no_pending_frames, expect_range, receive_delivery,
    recipient, register_ordinary, seed_notices, text, utc, uuid_key, write_rows,
};
pub async fn moved_notices(fixture: &impl WelcomeFixture, parked: bool) -> Result<()> {
    let parent = recipient(fixture).await?;
    let machine = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf604), true)
        .await?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    let org = fixture.organization_id()?;
    let unchanged = register_ordinary(
        &mut socket,
        &org,
        &fixture.workspace_id()?,
        &machine,
        "unchanged",
        0xf611,
    )
    .await?;
    seed_notices(fixture, &unchanged, 0, 1, true).await?;
    seed_notices(fixture, &parent, 1, 503, true).await?;
    let mut owner = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let (moved, captured) = reattach_and_bind_capturing(
        fixture,
        &mut owner,
        &mut socket,
        &parent,
        &machine,
        "moved",
        0xf6100,
    )
    .await?;
    assert!(captured.is_empty());
    for n in 1..=503 {
        if n == 501 && parked {
            fixture
                .resume_parked(&mut socket, &machine, "movedBacklogs")
                .await?;
        }
        let (message, generation) = receive_delivery(&mut socket).await?;
        assert_eq!(message.message_id().as_str(), uuid_key(n));
        assert_eq!(message.target(), &moved.address);
        assert_eq!(generation, Some(moved.generation));
    }
    assert_no_pending_frames(&mut socket).await
}
pub async fn parked_initial(fixture: &impl WelcomeFixture) -> Result<()> {
    let target = recipient(fixture).await?;
    seed_notices(fixture, &target, 1, 503, true).await?;
    let machine = fixture.machine_a()?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    expect_range(&mut socket, 1..=500).await?;
    fixture
        .resume_parked(&mut socket, &machine, "initialWelcome")
        .await?;
    expect_range(&mut socket, 501..=503).await?;
    assert_no_pending_frames(&mut socket).await
}

pub async fn deferred_direct(fixture: &impl WelcomeFixture, parked: bool) -> Result<()> {
    let target = recipient(fixture).await?;
    let machine = fixture.machine_a()?;
    let sender_machine = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf607), true)
        .await?;
    let mut sender_socket = fixture.connect_machine(&sender_machine.bearer, &[]).await?;
    let sender = register_ordinary(
        &mut sender_socket,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &sender_machine,
        "deferred-sender",
        0xf608,
    )
    .await?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    let now = utc(fixture.now_seconds())?;
    let mut queued = vec![];
    for i in 0..65 {
        let id = queue_direct_mail_id(
            &mut sender_socket,
            &sender,
            &target.address,
            "fill window",
            now,
            0x13000 + i * 2,
        )
        .await?;
        if i < 64 {
            assert_eq!(receive_delivery(&mut socket).await?.0.message_id(), &id);
        }
        queued.push(id);
    }
    assert_no_pending_frames(&mut socket).await?;
    // These notices sort before the direct queue but are never admitted by the refill.
    seed_notices(fixture, &target, 1, 2050, true).await?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET created_at=?1 WHERE message_kind='notice'",
        vec![text(&utc(fixture.now_seconds() - 1)?.to_rfc3339())],
        2050,
    )
    .await?;
    assert_eq!(
        send_receipt(
            &mut socket,
            queued.first().ok_or("missing first claim")?,
            central_link_protocol::ReceiptKind::Delivered { arrived_at: now },
            Some(target.generation),
            0x14001
        )
        .await?,
        central_link_protocol::ReceiptResult::Recorded
    );
    if parked {
        fixture
            .resume_parked(&mut socket, &machine, "deferredDirectCursor")
            .await?;
    }
    assert_eq!(
        receive_delivery(&mut socket).await?.0.message_id(),
        queued.get(64).ok_or("missing deferred claim")?
    );
    assert_no_pending_frames(&mut socket).await
}

pub async fn live_admission(fixture: &impl WelcomeFixture, remote: bool) -> Result<()> {
    let target = recipient(fixture).await?;
    let machine = fixture.machine_a()?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    let other = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0x19200), true)
        .await?;
    let mut sender = fixture.connect_machine(&other.bearer, &[]).await?;
    let session = register_ordinary(
        &mut sender,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &other,
        "live-sender",
        0x19201,
    )
    .await?;
    fixture.inject(Vec::new(), remote, 1).await?;
    let id = queue_direct_mail_id(
        &mut sender,
        &session,
        &target.address,
        "live delivery",
        utc(fixture.now_seconds())?,
        0x19204,
    )
    .await?;
    if remote {
        for _ in 0..1024 {
            if fixture.admissions().await? > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fixture.admissions().await?, 1);
        super::exercise_retry_gate(fixture, &mut socket).await?;
    }
    assert_eq!(receive_delivery(&mut socket).await?.0.message_id(), &id);
    assert_eq!(fixture.admissions().await?, 2);
    assert_no_pending_frames(&mut socket).await
}

/// Hold B just after commit, before it can retire A's original claims.
pub async fn saturated_return(fixture: &impl WelcomeFixture) -> Result<()> {
    use super::super::{
        AttachmentGeneration, ReattachSessionReply, authorize_reattach, reattach_raw,
    };
    let session = recipient(fixture).await?;
    let org = fixture.organization_id()?;
    let a = fixture.machine_a()?;
    let b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0x1a000), true)
        .await?;
    let mut second = fixture.connect_machine(&b.bearer, &[]).await?;
    let sender = register_ordinary(
        &mut second,
        &org,
        &fixture.workspace_id()?,
        &b,
        "aba-sender",
        0x1a002,
    )
    .await?;
    let now = utc(fixture.now_seconds())?;
    let mut queued = std::collections::BTreeSet::new();
    for index in 0..65 {
        let id = queue_direct_mail_id(
            &mut second,
            &sender,
            &session.address,
            "full window",
            now,
            0x1a100 + index * 2,
        )
        .await?;
        assert!(queued.insert(id));
    }
    // Welcome exhausts this small page before taking the next request. The
    // 65th row sets deferred and all 64 g1 claims remain unacknowledged.
    let mut first = fixture.connect_machine(&a.bearer, &[]).await?;
    let mut claimed = std::collections::BTreeSet::new();
    for _ in 0..64 {
        let (message, generation) = receive_delivery(&mut first).await?;
        assert_eq!(generation, Some(session.generation));
        assert!(queued.remove(message.message_id()));
        assert!(claimed.insert(message.message_id().clone()));
    }
    assert_eq!(queued.len(), 1);
    assert_no_pending_frames(&mut first).await?;
    let mut owner = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let (to_b, _) = authorize_reattach(
        fixture,
        &mut owner,
        &session.central_session_id,
        &b,
        "aba-on-b",
        session.generation,
        0x1a200,
    )
    .await?;
    let pause = "afterCentralCallDispatch";
    fixture.hold_central(pause).await?;
    let move_to_b = reattach_raw(&mut second, &org, to_b, "aba-on-b", 0x1a202);
    tokio::pin!(move_to_b);
    tokio::select! {
        early=&mut move_to_b=>return Err(format!("move bypassed hold: {early:?}").into()),
        held=fixture.until_held_central(pause)=>held?,
    }
    let g2 = AttachmentGeneration::try_from(2_u64)?;
    let g3 = AttachmentGeneration::try_from(3_u64)?;
    let original = session.address.session_id.as_str();
    let (to_a, _) = authorize_reattach(
        fixture,
        &mut owner,
        &session.central_session_id,
        &a,
        original,
        g2,
        0x1a205,
    )
    .await?;
    let reply = reattach_raw(&mut first, &org, to_a, original, 0x1a208).await?;
    assert!(
        matches!(reply,ReattachSessionReply::Reattached{attachment_generation,..} if attachment_generation==g3)
    );
    for _ in 0..64 {
        let (message, generation) = receive_delivery(&mut first).await?;
        assert_eq!(generation, Some(g3));
        assert!(claimed.remove(message.message_id()), "unexpected g3 claim");
    }
    assert!(claimed.is_empty());
    assert_no_pending_frames(&mut first).await?;
    fixture.release_central(pause).await?;
    assert!(
        matches!(move_to_b.await?,ReattachSessionReply::Reattached{attachment_generation,..} if attachment_generation==g2)
    );
    Ok(())
}
