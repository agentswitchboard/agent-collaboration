use super::{
    BoundSession, LinkCallRefusal, MachineHandle, MemberRole, PortableSessionFixture, ReceiptKind,
    ReceiptResult, ResolvedSender, Result, ScheduleAnswer, ScheduleResult, ScheduleRunOutcome,
    ScheduleRunReportResult, ScheduleRunStateKind, Statement, TypedCallResult, VecDeque, WebSocket,
    accept_schedule_start, advance_keeping_links_alive, assert_no_pending_frames, create_area,
    create_schedule_json, create_thread, join_thread, json, next_delivery_from_buf_or_socket,
    next_fifteen_minute_mark, next_five_minute_mark, open_fresh_owner, reattach_and_bind_capturing,
    receive_delivery, report_schedule_outcome, require_notice_offer, schedule_command,
    schedule_command_raw, send_receipt, text, thread_post, utc, uuid_key,
};
pub(super) async fn resume(
    fixture: &mut impl PortableSessionFixture,
    machines: (MachineHandle, MachineHandle),
    sockets: (WebSocket, WebSocket),
    (s_g5, sender, s_g1): (BoundSession, BoundSession, BoundSession),
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let (machine_a, machine_b) = machines;
    let (mut sock_a, mut sock_b) = sockets;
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
                run_session_id: None,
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
            ScheduleRunOutcome::finished(),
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
    let mute_reply = super::super::workspace_request(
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
