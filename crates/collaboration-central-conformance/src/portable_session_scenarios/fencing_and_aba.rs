//! Group 2: Confirmed A write overtaken at pre-apply barrier, competing CAS
//! against one expected generation, and same-enrollment A -> B -> A ABA fencing
//! for both EndSessionTarget::CentralId and Direct Mail receipts (D111 Option A).
use central_link_protocol::{AttachmentGeneration, ReceiptKind, ReceiptResult};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndSessionTarget, ReattachSessionRefusal, ReattachSessionReply,
};
use workspace_model::{ItemRef, WorkspaceAnswer, WorkspaceResult};

use super::{
    MACHINE_B, PortableSessionFixture, authorize_reattach, create_area, create_thread, end_session,
    install_owner_and_member_floors, owner_with_fresh_2fa, queue_direct_mail_id,
    reattach_and_bind_capturing, reattach_raw, reattach_raw_capturing, receive_delivery,
    register_ordinary, send_receipt, text, thread_post, thread_post_count, utc, uuid_key,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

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

    // Submitting retained g1 receipt (same message_id, same socket A, same enrollment A, gen=1)
    // MUST be refused with NoSuchMessage and leave M1 queued!
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &aba_mail_id,
            ReceiptKind::Delivered { arrived_at: now },
            Some(AttachmentGeneration::INITIAL),
            0xd240,
        )
        .await?,
        ReceiptResult::NoSuchMessage
    );
    let still_queued = fixture
        .read(Statement {
            sql: "SELECT state FROM mail_messages WHERE message_id=?",
            args: vec![text(aba_mail_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(still_queued, vec![vec![text("queued")]]);

    // Submitting g3 receipt settles M1 once!
    assert_eq!(
        send_receipt(
            &mut sock_a,
            &aba_mail_id,
            ReceiptKind::Delivered { arrived_at: now },
            Some(gen_g3),
            0xd242,
        )
        .await?,
        ReceiptResult::Recorded
    );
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
    Ok(())
}
