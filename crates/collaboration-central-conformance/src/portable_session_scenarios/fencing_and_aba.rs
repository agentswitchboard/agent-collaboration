//! Group 2: Confirmed A write overtaken at pre-apply barrier, competing CAS
//! against one expected generation, and same-enrollment A -> B -> A ABA fencing
//! for both EndSessionTarget::CentralId and Direct Mail receipts (D111 Option A).
use central_link_protocol::{
    AttachmentGeneration, CorrelationId, DataFrame, LinkFrame, Receipt, ReceiptBatch, ReceiptKind,
    ReceiptResult, SOCKET_DIRECT_MAIL_LIMIT,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndSessionTarget, ReattachSessionRefusal, ReattachSessionReply,
};
use workspace_model::{ItemRef, WorkspaceAnswer, WorkspaceResult};

use super::{
    MACHINE_B, PortableSessionFixture, assert_no_pending_frames, authorize_reattach, create_area,
    create_thread, end_session, install_owner_and_member_floors, owner_with_fresh_2fa,
    queue_direct_mail_id, reattach_and_bind_capturing, reattach_raw, reattach_raw_capturing,
    receive_delivery, register_ordinary, send_machine_frame, send_receipt, text, thread_post,
    thread_post_count, utc, uuid_key,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

async fn send_receipt_capturing(
    socket: &mut reqwest_websocket::WebSocket,
    message_id: &workspace_ids::MessageId,
    kind: ReceiptKind,
    target_generation: Option<AttachmentGeneration>,
    key: u32,
) -> Result<(ReceiptResult, Vec<LinkFrame>)> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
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
    let mut captured = Vec::new();
    loop {
        match receive_frame(socket).await? {
            LinkFrame::Data(DataFrame::ReceiptResults {
                correlation_id,
                results,
            }) if correlation_id == correlation => {
                let [result] = results.as_slice() else {
                    return Err(format!("expected 1 receipt result, got {results:?}").into());
                };
                return Ok((*result, captured));
            }
            frame @ LinkFrame::Data(DataFrame::Deliver { .. }) => captured.push(frame),
            other => {
                return Err(
                    format!("unexpected frame waiting for receipt result: {other:?}").into(),
                );
            }
        }
    }
}

async fn next_delivery_frame(
    captured: Vec<central_link_protocol::LinkFrame>,
    socket: &mut reqwest_websocket::WebSocket,
) -> Result<(
    Box<central_link_protocol::DeliveryMessage>,
    Option<AttachmentGeneration>,
)> {
    let frame = match captured.into_iter().next() {
        Some(f) => f,
        None => receive_frame(socket).await?,
    };
    let central_link_protocol::LinkFrame::Data(central_link_protocol::DataFrame::Deliver {
        message,
        target_generation,
        ..
    }) = frame
    else {
        return Err(format!("expected DataFrame::Deliver, got {frame:?}").into());
    };
    Ok((message, target_generation))
}

pub async fn run_fencing_and_aba_races(fixture: &mut impl PortableSessionFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd201), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;

    // Register & confirm S on A (g1) with a healthy A connection and enrollment.
    let session_a_g1 =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "aba-session", 0xd210).await?;
    let sender =
        register_ordinary(&mut sock_b, &org, &ws, &machine_b, "aba-sender", 0xd212).await?;
    let area_id = create_area(
        &mut sock_a,
        &ws,
        &session_a_g1,
        "Fence Area",
        "Fencing control",
        0xd214,
    )
    .await?;
    let thread_id = create_thread(
        &mut sock_a,
        &ws,
        &session_a_g1,
        area_id,
        "Fence Thread",
        "post 1",
        0xd216,
    )
    .await?;
    // Confirm secret is already `confirmed` so first-confirmation CAS cannot explain refusal.
    let confirmed = fixture
        .read(Statement {
            sql: "SELECT secret_binding_state FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a_g1.central_session_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(confirmed, vec![vec![text("confirmed")]]);

    // Queue a DM M1 to S while on A(g1) and capture A's g1 offer (withholding receipt for ABA test).
    let now = utc(fixture.now_seconds())?;
    let aba_mail_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &session_a_g1.address,
        "aba fenced mail",
        now,
        0xd218,
    )
    .await?;
    let (offer_g1, gen_g1) = receive_delivery(&mut sock_a).await?;
    assert_eq!(offer_g1.message_id(), &aba_mail_id);
    assert_eq!(gen_g1, Some(AttachmentGeneration::INITIAL));

    // --- 1. Confirmed A workspace write held at BeforeWorkspaceRequestApplying across B's reattach ---
    let posts_before =
        thread_post_count(&mut sock_b, &ws, &sender, thread_id.clone(), 0xd21c).await?;
    fixture
        .hold_central("beforeWorkspaceRequestApplying")
        .await?;
    let (session_b_g2, captured_g2, a_result) = {
        let held_a_write = thread_post(
            &mut sock_a,
            &ws,
            &session_a_g1,
            thread_id.clone(),
            "must be fenced",
            0xd220,
        );
        tokio::pin!(held_a_write);

        // Wait for A's request to enter the pre-apply barrier, then commit A -> B (g2) while A stays healthy.
        let (session_b_g2, captured_g2) = tokio::select! {
            early = &mut held_a_write => {
                return Err(format!("confirmed A write finished before barrier: {early:?}").into());
            }
            reached = fixture.until_held_central("beforeWorkspaceRequestApplying") => {
                reached?;
                let (moved, frames) = reattach_and_bind_capturing(
                    fixture,
                    &mut owner_sock,
                    &mut sock_b,
                    &session_a_g1,
                    &machine_b,
                    "aba-on-b",
                    0xd222,
                )
                .await?;
                // Witness gen 2 committed before releasing A.
                let gen_now = fixture
                    .read(Statement {
                        sql: "SELECT attachment_generation FROM actor_machine_sessions WHERE central_session_id=?",
                        args: vec![text(session_a_g1.central_session_id.as_str())],
                    })
                    .await?
                    .rows;
                assert_eq!(gen_now, vec![vec![SqlValue::Integer(2_i64.try_into()?)]]);
                fixture
                    .release_central("beforeWorkspaceRequestApplying")
                    .await?;
                (moved, frames)
            }
        };
        let a_result = held_a_write.await?;
        (session_b_g2, captured_g2, a_result)
    };
    // Drain B's live g2 offer of aba_mail_id BEFORE issuing any other request on sock_b!
    let (offer_g2, gen_g2) = next_delivery_frame(captured_g2, &mut sock_b).await?;
    assert_eq!(offer_g2.message_id(), &aba_mail_id);
    assert_eq!(gen_g2, Some(AttachmentGeneration::try_from(2_u64)?));

    assert!(
        matches!(a_result.result, WorkspaceResult::Refused(_)),
        "overtaken confirmed A write must be refused, got {a_result:?}"
    );
    let posts_after =
        thread_post_count(&mut sock_b, &ws, &sender, thread_id.clone(), 0xd22a).await?;
    assert_eq!(posts_after, posts_before);

    // --- 2. Competing concurrent CAS against generation 2: two ready carriers overlap in flight ---
    let (winner_auth, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &session_b_g2.central_session_id,
        &machine_a,
        "aba-session",
        session_b_g2.generation,
        0xd230,
    )
    .await?;
    let (loser_auth, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &session_b_g2.central_session_id,
        &machine_b,
        "aba-b-alt",
        session_b_g2.generation,
        0xd234,
    )
    .await?;
    // Hold BeforeSessionTransaction so the first arriving valid g2 claim on sock_b
    // pauses in flight right before acquiring the central turn while sock_a's competing
    // valid g2 claim executes concurrently on the second ready carrier!
    fixture.hold_central("beforeSessionTransaction").await?;
    let (loser_reply, win_reply, captured_g3) = {
        let held_loser = reattach_raw(&mut sock_b, &org, loser_auth.clone(), "aba-b-alt", 0xd23a);
        tokio::pin!(held_loser);
        let (win_reply, captured_g3) = tokio::select! {
            early = &mut held_loser => {
                return Err(format!("competing g2 claim finished before barrier: {early:?}").into());
            }
            reached = fixture.until_held_central("beforeSessionTransaction") => {
                reached?;
                // Move B(g2) -> A(g3) back onto the EXACT same (machine_a, enrollment_a, "aba-session")
                // while sock_b's competing g2 claim is genuinely in flight on Central!
                let winner = reattach_raw_capturing(
                    &mut sock_a,
                    &org,
                    winner_auth.clone(),
                    "aba-session",
                    0xd238,
                )
                .await?;
                fixture.release_central("beforeSessionTransaction").await?;
                winner
            }
        };
        let loser_reply = held_loser.await?;
        (loser_reply, win_reply, captured_g3)
    };
    let ReattachSessionReply::Reattached {
        central_session_id,
        address,
        enrollment_id,
        attachment_generation: gen_g3,
        secret: secret_g3,
    } = win_reply
    else {
        return Err(format!("expected A(g3) winner, got {win_reply:?}").into());
    };
    assert_eq!(central_session_id, session_a_g1.central_session_id);
    assert_eq!(address, session_a_g1.address);
    assert_eq!(enrollment_id, session_a_g1.enrollment_id);
    assert_eq!(gen_g3, AttachmentGeneration::try_from(3_u64)?);

    // The concurrently overlapping competing claim against g2 loses cleanly with StaleAttachmentGeneration.
    assert_eq!(
        loser_reply,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::StaleAttachmentGeneration {},
        }
    );
    // Verify exact grant consumption state: ONLY winner_auth is consumed; loser_auth stays pending/unconsumed.
    let auth_states = fixture
        .read(Statement {
            sql: "SELECT authorization_id, state, consumed_at IS NOT NULL FROM actor_session_reattachment_authorizations WHERE authorization_id IN (?, ?) ORDER BY authorization_id",
            args: vec![text(winner_auth.as_str()), text(loser_auth.as_str())],
        })
        .await?
        .rows;
    let mut expected_auth_states = vec![
        vec![
            text(winner_auth.as_str()),
            text("consumed"),
            SqlValue::Integer(1_i64.try_into()?),
        ],
        vec![
            text(loser_auth.as_str()),
            text("issued"),
            SqlValue::Integer(0_i64.try_into()?),
        ],
    ];
    expected_auth_states.sort_by(|left, right| match (left.first(), right.first()) {
        (Some(SqlValue::Text(a)), Some(SqlValue::Text(b))) => a.cmp(b),
        _ => std::cmp::Ordering::Equal,
    });
    assert_eq!(auth_states, expected_auth_states);

    // --- 3. A(g1) -> B(g2) -> A(g3) ABA fencing on the EXACT same A socket & enrollment ---
    // Already-connected A receives a fresh g3 offer for the SAME aba_mail_id!
    let (offer_g3, offered_gen_g3) = next_delivery_frame(captured_g3, &mut sock_a).await?;
    assert_eq!(offer_g3.message_id(), &aba_mail_id);
    assert_eq!(offered_gen_g3, Some(gen_g3));

    // Fill the remaining SOCKET_DIRECT_MAIL_LIMIT - 1 (63) slots on sock_a while
    // holding aba_mail_id's g3 receipt, then enqueue one 65th deferred DM (`waiting_dm`).
    for idx in 0..(SOCKET_DIRECT_MAIL_LIMIT - 1) {
        let filler_id = queue_direct_mail_id(
            &mut sock_b,
            &sender,
            &address,
            &format!("aba capacity filler #{idx}"),
            now,
            0xd260 + u32::try_from(idx * 2)?,
        )
        .await?;
        let (filler_offer, filler_gen) = receive_delivery(&mut sock_a).await?;
        assert_eq!(filler_offer.message_id(), &filler_id);
        assert_eq!(filler_gen, Some(gen_g3));
    }
    let waiting_dm = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &address,
        "deferred behind full 64-slot ABA socket",
        now,
        0xd2fe,
    )
    .await?;
    assert_no_pending_frames(&mut sock_a).await?;

    // Submitting retained g1 receipt (same message_id, same socket A, same enrollment A, gen=1)
    // MUST be refused with NoSuchMessage, leave M1 queued, AND MUST NOT release the live g3
    // socket claim or trigger a premature deferred refill!
    let (stale_res, stale_captured) = send_receipt_capturing(
        &mut sock_a,
        &aba_mail_id,
        ReceiptKind::Delivered { arrived_at: now },
        Some(AttachmentGeneration::INITIAL),
        0xd240,
    )
    .await?;
    assert_eq!(stale_res, ReceiptResult::NoSuchMessage);
    assert!(
        stale_captured.is_empty(),
        "stale g1 receipt must not trigger any delivery frame: {stale_captured:?}"
    );
    // A late inbox read from the old attachment cannot settle g3's delivery
    // even when it names the same machine, enrollment and session.
    let (stale_seen, captured) = send_receipt_capturing(
        &mut sock_a,
        &aba_mail_id,
        ReceiptKind::Seen { completed_at: now },
        Some(AttachmentGeneration::INITIAL),
        0xd241,
    )
    .await?;
    assert_eq!(stale_seen, ReceiptResult::NoSuchMessage);
    assert!(
        captured.is_empty(),
        "stale Seen released a slot: {captured:?}"
    );
    assert_no_pending_frames(&mut sock_a).await?;
    let still_queued = fixture
        .read(Statement {
            sql: "SELECT state FROM mail_messages WHERE message_id=?",
            args: vec![text(aba_mail_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(still_queued, vec![vec![text("queued")]]);

    // Submitting the matching g3 receipt settles M1 once, releases ONLY M1's slot,
    // and unlocks deferred refill of `waiting_dm` exactly once (never re-offering M1)!
    let (fresh_delivered, captured_after_g3) = send_receipt_capturing(
        &mut sock_a,
        &aba_mail_id,
        ReceiptKind::Delivered { arrived_at: now },
        Some(gen_g3),
        0xd242,
    )
    .await?;
    assert_eq!(fresh_delivered, ReceiptResult::Recorded);
    let (refilled_offer, refilled_gen) =
        next_delivery_frame(captured_after_g3, &mut sock_a).await?;
    assert_eq!(refilled_offer.message_id(), &waiting_dm);
    assert_eq!(refilled_gen, Some(gen_g3));
    assert_no_pending_frames(&mut sock_a).await?;

    assert_eq!(
        send_receipt(
            &mut sock_a,
            &aba_mail_id,
            ReceiptKind::Seen { completed_at: now },
            Some(gen_g3),
            0xd244,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_no_pending_frames(&mut sock_a).await?;

    // ABA End: EndSessionTarget::CentralId with g1 MUST return NoSuchSession and NOT end S!
    assert_eq!(
        end_session(
            &mut sock_a,
            &org,
            EndSessionTarget::CentralId {
                session_id: central_session_id.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            0xd246,
        )
        .await?,
        EndFleetSessionReply::NoSuchSession {}
    );
    // EndSessionTarget::Address MUST ALSO be refused (gen=3 > 1).
    assert_eq!(
        end_session(
            &mut sock_a,
            &org,
            EndSessionTarget::Address {
                agent_session_id: "aba-session".parse()?,
            },
            0xd248,
        )
        .await?,
        EndFleetSessionReply::NoSuchSession {}
    );
    // S is still active and can still write with its g3 secret!
    let session_a_g3 = super::BoundSession {
        central_session_id: central_session_id.clone(),
        address,
        enrollment_id,
        generation: gen_g3,
        secret: secret_g3,
    };
    let g3_post = thread_post(
        &mut sock_a,
        &ws,
        &session_a_g3,
        thread_id,
        "alive at g3",
        0xd24a,
    )
    .await?;
    assert!(matches!(
        g3_post.result,
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(_),
            ..
        })
    ));

    // Fresh EndSessionTarget::CentralId with g3 permanently ends S.
    assert!(matches!(
        end_session(
            &mut sock_a,
            &org,
            EndSessionTarget::CentralId {
                session_id: central_session_id,
                attachment_generation: gen_g3,
            },
            0xd24c,
        )
        .await?,
        EndFleetSessionReply::Settled { .. }
    ));
    drop(sock_a);
    drop(sock_b);
    verify_moved_away_full_window_retirement(fixture, &org, &ws, &machine_a, &machine_b).await
}

/// Proves that moving a session off an open socket whose 64-slot direct-mail
/// window is completely full retires ONLY the moved-away claims before any
/// cutoff, receipt, or reconnect:
/// - Keep both A and B open without receipts on A or time advance.
/// - Fill A's 64 slots with 1 unchanged session claim + 63 departing session claims.
/// - Move departing session S from A -> B, then move arriving session T (with a
///   queued original DM) from B -> A.
/// - Assert T's original queued DM delivers on A at g2 before any cutoff/reconnect.
/// - Assert stale g1 receipt for T's DM does NOT clear T's g2 claim AND the
///   unchanged session's valid g1 claim remains protected (proven by exact 64-slot
///   capacity overflow + settling unchanged claim to release the 65th offer).
async fn verify_moved_away_full_window_retirement(
    fixture: &impl PortableSessionFixture,
    org: &fleet_identity_protocol::OrganizationId,
    ws: &workspace_ids::WorkspaceId,
    machine_a: &super::MachineHandle,
    machine_b: &super::MachineHandle,
) -> Result<()> {
    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_no_pending_frames(&mut sock_b).await?;

    let u_unchanged =
        register_ordinary(&mut sock_a, org, ws, machine_a, "retire-unchanged", 0xde00).await?;
    let s_departing =
        register_ordinary(&mut sock_a, org, ws, machine_a, "retire-departing", 0xde02).await?;
    let t_arriving =
        register_ordinary(&mut sock_b, org, ws, machine_b, "retire-arriving", 0xde04).await?;
    let sender =
        register_ordinary(&mut sock_b, org, ws, machine_b, "retire-sender", 0xde06).await?;

    let now = utc(fixture.now_seconds())?;
    // Slot 1/64 on A: unchanged valid claim (withheld receipt).
    let u_dm_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &u_unchanged.address,
        "unchanged session valid claim on A",
        now,
        0xde10,
    )
    .await?;
    let (u_offer, u_gen) = receive_delivery(&mut sock_a).await?;
    assert_eq!(u_offer.message_id(), &u_dm_id);
    assert_eq!(u_offer.target(), &u_unchanged.address);
    assert_eq!(u_gen, Some(AttachmentGeneration::INITIAL));

    // Slots 2..64/64 on A: 63 departing session claims (all receipts withheld, no deferred yet).
    let departing_count = SOCKET_DIRECT_MAIL_LIMIT - 1;
    let mut s_dm_ids = Vec::with_capacity(departing_count);
    for idx in 0..departing_count {
        let key = 0xde20 + u32::try_from(idx * 2)?;
        let dm_id = queue_direct_mail_id(
            &mut sock_b,
            &sender,
            &s_departing.address,
            &format!("departing session claim #{idx}"),
            now,
            key,
        )
        .await?;
        let (offer, offer_gen) = receive_delivery(&mut sock_a).await?;
        assert_eq!(offer.message_id(), &dm_id);
        assert_eq!(offer.target(), &s_departing.address);
        assert_eq!(offer_gen, Some(AttachmentGeneration::INITIAL));
        s_dm_ids.push(dm_id);
    }

    // Queue T's original DM while T is on B and withhold B's receipt so it stays queued.
    let t_dm_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &t_arriving.address,
        "arriving session original queued DM",
        now,
        0xdf00,
    )
    .await?;
    let (t_offer_b, t_gen_b) = receive_delivery(&mut sock_b).await?;
    assert_eq!(t_offer_b.message_id(), &t_dm_id);
    assert_eq!(t_offer_b.target(), &t_arriving.address);
    assert_eq!(t_gen_b, Some(AttachmentGeneration::INITIAL));

    // Move departing session S: A(g1) -> B(g2). Keep BOTH sockets open, zero receipts, zero clock advance!
    let mut owner_sock = fixture
        .connect_person(&owner_with_fresh_2fa(org, fixture.now_seconds())?, 300, 600)
        .await?;
    let (s_g2, _captured_b) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_departing,
        machine_b,
        "retire-departed-on-b",
        0xdf10,
    )
    .await?;
    assert_eq!(s_g2.generation, AttachmentGeneration::try_from(2_u64)?);

    // Move arriving session T: B(g1) -> A(g2) on the ALREADY-OPEN sock_a!
    // T's original queued DM MUST arrive immediately on sock_a before any cutoff or reconnect!
    let mut owner_sock = fixture
        .connect_person(&owner_with_fresh_2fa(org, fixture.now_seconds())?, 300, 600)
        .await?;
    let (t_g2, captured_a) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &t_arriving,
        machine_a,
        "retire-arrived-on-a",
        0xdf20,
    )
    .await?;
    let gen_g2 = AttachmentGeneration::try_from(2_u64)?;
    assert_eq!(t_g2.generation, gen_g2);

    let (t_offer_a, t_gen_a) = next_delivery_frame(captured_a, &mut sock_a)
        .await
        .map_err(|e| format!("arriving T original DM on sock_a after S retired: {e}"))?;
    assert_eq!(t_offer_a.message_id(), &t_dm_id);
    assert_eq!(t_offer_a.target(), &t_g2.address);
    assert_eq!(t_gen_a, Some(gen_g2));
    assert_no_pending_frames(&mut sock_a).await?;

    // Stale g1 receipt for T's DM and stale g1 receipt for departed S's DM MUST be refused
    // and MUST NOT clear T's g2 claim (or U's unchanged g1 claim).
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &t_dm_id,
            ReceiptKind::Delivered { arrived_at: now },
            Some(AttachmentGeneration::INITIAL),
            0xdf30,
        )
        .await?,
        ReceiptResult::NoSuchMessage
    );
    let first_departed = s_dm_ids
        .first()
        .ok_or("expected at least one departed DM")?;
    assert_eq!(
        send_receipt(
            &mut sock_a,
            first_departed,
            ReceiptKind::Delivered { arrived_at: now },
            Some(AttachmentGeneration::INITIAL),
            0xdf32,
        )
        .await?,
        ReceiptResult::NoSuchMessage
    );

    // Fill the remaining 62 slots on A (1 unchanged u_dm_id + 1 t_dm_id(g2) + 62 = 64).
    // If either u_dm_id or t_dm_id had been wrongly cleared, the 63rd overflow DM below
    // would be delivered immediately instead of deferred!
    let filler_count = SOCKET_DIRECT_MAIL_LIMIT - 2;
    for idx in 0..filler_count {
        let key = 0xdf40 + u32::try_from(idx * 2)?;
        let dm_id = queue_direct_mail_id(
            &mut sock_b,
            &sender,
            &t_g2.address,
            &format!("post-retire capacity filler #{idx}"),
            now,
            key,
        )
        .await?;
        let (offer, offer_gen) = receive_delivery(&mut sock_a).await?;
        assert_eq!(offer.message_id(), &dm_id);
        assert_eq!(offer.target(), &t_g2.address);
        assert_eq!(offer_gen, Some(gen_g2));
    }
    let overflow_dm_id = queue_direct_mail_id(
        &mut sock_b,
        &sender,
        &t_g2.address,
        "overflow DM proving unchanged and g2 claims remain",
        now,
        0xdfe0,
    )
    .await?;
    assert_no_pending_frames(&mut sock_a).await?;

    // Settling the unchanged valid claim u_dm_id (g1) frees slot 1 and immediately delivers overflow_dm_id!
    let (u_delivered, captured_after_u_del) = send_receipt_capturing(
        &mut sock_a,
        &u_dm_id,
        ReceiptKind::Delivered { arrived_at: now },
        Some(AttachmentGeneration::INITIAL),
        0xdfe4,
    )
    .await?;
    assert_eq!(u_delivered, ReceiptResult::Recorded);
    let (overflow_offer, overflow_gen) =
        next_delivery_frame(captured_after_u_del, &mut sock_a).await?;
    assert_eq!(overflow_offer.message_id(), &overflow_dm_id);
    assert_eq!(overflow_offer.target(), &t_g2.address);
    assert_eq!(overflow_gen, Some(gen_g2));
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &u_dm_id,
            ReceiptKind::Seen { completed_at: now },
            Some(AttachmentGeneration::INITIAL),
            0xdfe6,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &t_dm_id,
            ReceiptKind::Delivered { arrived_at: now },
            Some(gen_g2),
            0xdfe8,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &t_dm_id,
            ReceiptKind::Seen { completed_at: now },
            Some(gen_g2),
            0xdfea,
        )
        .await?,
        ReceiptResult::Recorded
    );
    assert_no_pending_frames(&mut sock_a).await?;
    Ok(())
}
