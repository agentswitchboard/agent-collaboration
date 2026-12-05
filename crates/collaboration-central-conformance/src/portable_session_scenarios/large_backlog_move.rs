//! Dual-host conformance proof for C4 & F4:
//! More than 100 queued messages (125 DMs) plus a queued board notice targeting `S`
//! stream to already-connected `B` on `ReattachSession` without reconnecting
//! `B` or sending any unrelated call on `B`, with exact original eligible IDs,
//! zero lost/duplicate deliveries, and ZERO re-offer of an unchanged session's
//! still-queued board notice on `B`.
use std::collections::{BTreeSet, VecDeque};

use central_link_protocol::{
    AttachmentGeneration, CorrelationId, DataFrame, LinkFrame, Receipt, ReceiptBatch, ReceiptKind,
    ReceiptResult,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;

use super::{
    MACHINE_B, MACHINE_C, PortableSessionFixture, advance_keeping_links_alive,
    assert_no_pending_frames, create_area, create_thread, install_owner_and_member_floors,
    join_thread, owner_with_fresh_2fa, queue_direct_mail_id, reattach_and_bind_capturing,
    receive_delivery, register_ordinary, send_machine_frame, send_receipt, text, thread_post, utc,
    uuid_key, workspace_request,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

const FIFTEEN_MINUTES: i64 = 900;
const LARGE_BACKLOG_COUNT: usize = 125;

fn next_fifteen_minute_mark(now_seconds: i64) -> i64 {
    (now_seconds.div_euclid(FIFTEEN_MINUTES) + 1) * FIFTEEN_MINUTES
}

async fn open_fresh_owner(
    fixture: &impl PortableSessionFixture,
    org: &OrganizationId,
) -> Result<WebSocket> {
    fixture
        .connect_person(&owner_with_fresh_2fa(org, fixture.now_seconds())?, 300, 600)
        .await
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
    let unchanged_b =
        register_ordinary(&mut sock_b, &org, &ws, &machine_b, "unchanged-on-b", 0xd611).await?;
    let sender =
        register_ordinary(&mut sock_c, &org, &ws, &machine_c, "backlog-sender", 0xd612).await?;

    // Stage and fire board notices on separate threads/windows for unchanged_b (on B)
    // and s_g1 (on A), withholding both receipts so unchanged_b's notice stays queued on B
    // while s_g1 moves A -> B without any same-tick central_turn contention!
    let area_id = create_area(
        &mut sock_c,
        &ws,
        &sender,
        "Backlog Scope Area",
        "Proves move refill excludes unchanged sessions",
        0xd613,
    )
    .await?;
    let unchanged_thread = create_thread(
        &mut sock_c,
        &ws,
        &sender,
        area_id.clone(),
        "Unchanged Session Thread",
        "opening post",
        0xd615,
    )
    .await?;
    let mute_reply = workspace_request(
        &mut sock_c,
        &ws,
        &sender,
        workspace_model::WorkspaceOperation::SetNotifications {
            thread_id: unchanged_thread.clone(),
            setting: workspace_model::NotificationSetting::Off,
        },
        0xd617,
    )
    .await?;
    assert!(matches!(
        mute_reply.result,
        workspace_model::WorkspaceResult::Done(_)
    ));
    join_thread(
        &mut sock_b,
        &ws,
        &unchanged_b,
        unchanged_thread.clone(),
        workspace_model::MemberRole::Observer,
        0xd619,
    )
    .await?;
    let n_due_1 = next_fifteen_minute_mark(fixture.now_seconds());
    let post_1 = thread_post(
        &mut sock_c,
        &ws,
        &sender,
        unchanged_thread,
        "unchanged notice trigger",
        0xd61b,
    )
    .await?;
    assert!(matches!(
        post_1.result,
        workspace_model::WorkspaceResult::Done(workspace_model::WorkspaceAnswer::Created { .. })
    ));
    advance_keeping_links_alive(
        fixture,
        n_due_1,
        &mut [
            (&machine_a, &mut sock_a),
            (&machine_b, &mut sock_b),
            (&machine_c, &mut sock_c),
        ],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (unchanged_notice, unchanged_gen) = receive_delivery(&mut sock_b)
        .await
        .map_err(|e| format!("initial unchanged_b notice on sock_b: {e}"))?;
    assert_eq!(unchanged_notice.target(), &unchanged_b.address);
    assert_eq!(unchanged_gen, Some(AttachmentGeneration::INITIAL));
    let unchanged_notice_id = unchanged_notice.message_id().clone();

    let moved_thread = create_thread(
        &mut sock_c,
        &ws,
        &sender,
        area_id,
        "Moved Session Thread",
        "opening post",
        0xd61d,
    )
    .await?;
    let mute_reply_2 = workspace_request(
        &mut sock_c,
        &ws,
        &sender,
        workspace_model::WorkspaceOperation::SetNotifications {
            thread_id: moved_thread.clone(),
            setting: workspace_model::NotificationSetting::Off,
        },
        0xd61f,
    )
    .await?;
    assert!(matches!(
        mute_reply_2.result,
        workspace_model::WorkspaceResult::Done(_)
    ));
    join_thread(
        &mut sock_a,
        &ws,
        &s_g1,
        moved_thread.clone(),
        workspace_model::MemberRole::Observer,
        0xd621,
    )
    .await?;
    let n_due_2 = next_fifteen_minute_mark(fixture.now_seconds());
    let post_2 = thread_post(
        &mut sock_c,
        &ws,
        &sender,
        moved_thread,
        "moved notice trigger",
        0xd623,
    )
    .await?;
    assert!(matches!(
        post_2.result,
        workspace_model::WorkspaceResult::Done(workspace_model::WorkspaceAnswer::Created { .. })
    ));
    advance_keeping_links_alive(
        fixture,
        n_due_2,
        &mut [
            (&machine_a, &mut sock_a),
            (&machine_b, &mut sock_b),
            (&machine_c, &mut sock_c),
        ],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    let (moved_notice_a, moved_notice_gen_a) = receive_delivery(&mut sock_a)
        .await
        .map_err(|e| format!("initial s_g1 notice on sock_a: {e}"))?;
    assert_eq!(moved_notice_a.target(), &s_g1.address);
    assert_eq!(moved_notice_gen_a, Some(AttachmentGeneration::INITIAL));
    let moved_notice_id = moved_notice_a.message_id().clone();
    assert_ne!(unchanged_notice_id, moved_notice_id);

    // Disconnect A so all 125 DMs + moved_notice_id stay durably queued for S without A-side offers.
    drop(sock_a);

    let sent_at = utc(fixture.now_seconds())?;
    let mut expected_dm_ids = BTreeSet::new();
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
        assert!(expected_dm_ids.insert(message_id));
    }
    assert_eq!(expected_dm_ids.len(), LARGE_BACKLOG_COUNT);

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
            i64::try_from(LARGE_BACKLOG_COUNT + 1)?.try_into()?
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
        0xd640,
    )
    .await?;
    assert_eq!(s_g2.generation, AttachmentGeneration::try_from(2_u64)?);

    let mut b_buf = VecDeque::from(captured_b);
    let mut received_dm_ids = BTreeSet::new();
    let mut received_moved_notice = false;
    let now_ack = utc(fixture.now_seconds())?;
    let mut batch_index = 0_u32;
    // Per-socket direct mail offer capacity is `SOCKET_DIRECT_MAIL_LIMIT` (64).
    // Receive moved_notice_id + each window of up to `SOCKET_DIRECT_MAIL_LIMIT` DMs
    // and settle receipts on the SAME already-connected socket; unchanged_b's still-queued
    // notice MUST NEVER be re-offered!
    let window_limit = central_link_protocol::SOCKET_DIRECT_MAIL_LIMIT;
    while received_dm_ids.len() < LARGE_BACKLOG_COUNT || !received_moved_notice {
        let remaining_dms = LARGE_BACKLOG_COUNT - received_dm_ids.len();
        let target_batch = remaining_dms.min(window_limit);
        let mut batch_dm_ids = Vec::with_capacity(target_batch);
        while batch_dm_ids.len() < target_batch || (!received_moved_notice && remaining_dms == 0) {
            let (msg, target_gen) = match b_buf.pop_front() {
                Some(LinkFrame::Data(DataFrame::Deliver {
                    message,
                    target_generation,
                    ..
                })) => (message, target_generation),
                Some(other) => {
                    return Err(format!("unexpected frame buffered on B: {other:?}").into());
                }
                None => receive_delivery(&mut sock_b).await.map_err(|e| {
                    format!(
                        "backlog refill on sock_b (received_dms={}, received_notice={received_moved_notice}, batch_dms={}, target_batch={target_batch}): {e}",
                        received_dm_ids.len(),
                        batch_dm_ids.len(),
                    )
                })?,
            };
            let message_id = msg.message_id().clone();
            assert_ne!(
                message_id, unchanged_notice_id,
                "unchanged session notice on B must NOT be re-offered when another session moves"
            );
            assert_eq!(msg.target(), &s_g2.address);
            assert_eq!(target_gen, Some(s_g2.generation));
            if message_id == moved_notice_id {
                assert!(
                    !received_moved_notice,
                    "duplicate moved-session notice delivery for {message_id}"
                );
                received_moved_notice = true;
            } else {
                assert!(
                    received_dm_ids.insert(message_id.clone()),
                    "duplicate backlog delivery for {message_id}"
                );
                batch_dm_ids.push(message_id);
            }
        }
        if !batch_dm_ids.is_empty() {
            let delivered_batch: Vec<Receipt> = batch_dm_ids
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

            let seen_batch: Vec<Receipt> = batch_dm_ids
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
    }
    assert!(received_moved_notice);
    assert_eq!(received_dm_ids, expected_dm_ids);
    assert!(
        b_buf.is_empty(),
        "unexpected extra buffered deliveries on B: {b_buf:?}"
    );
    assert_eq!(
        send_receipt(
            &mut sock_b,
            &moved_notice_id,
            ReceiptKind::Delivered {
                arrived_at: now_ack,
            },
            Some(s_g2.generation),
            0xd9f0,
        )
        .await?,
        ReceiptResult::Recorded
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
    // Confirm unchanged_b's notice was genuinely still queued the entire time!
    let unchanged_state = fixture
        .read(Statement {
            sql: "SELECT state FROM mail_messages WHERE message_id=?",
            args: vec![text(unchanged_notice_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(unchanged_state, vec![vec![text("queued")]]);
    assert_no_pending_frames(&mut sock_b).await?;
    Ok(())
}
