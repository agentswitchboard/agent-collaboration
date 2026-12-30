use super::{
    AttachmentGeneration, BoundSession, FIVE_MINUTES, MachineHandle, PortableSessionFixture,
    Result, ScheduleAnswer, ScheduleResult, ScheduleRunOutcome, ScheduleRunReportResult,
    ScheduleRunStateKind, StartScheduleRunAdmission, WebSocket, accept_schedule_start,
    advance_keeping_links_alive, assert_no_pending_frames, assert_run_dispatched_attachment,
    create_schedule_json, json, next_five_minute_mark, open_fresh_owner,
    reattach_and_bind_capturing, receive_schedule_start, reply_schedule_start,
    report_schedule_outcome, schedule_command, utc, verify_fenced_starting_settles_unconfirmed,
};
pub(super) async fn resume(
    fixture: &mut impl PortableSessionFixture,
    machines: (MachineHandle, MachineHandle),
    sockets: (WebSocket, WebSocket),
    s_g4_b: BoundSession,
) -> Result<()> {
    let org = fixture.organization_id()?;

    let (machine_a, machine_b) = machines;
    let (mut sock_a, mut sock_b) = sockets;
    // --- 2. ABA same physical tuple (machine_a, enrollment_a, "starting-s") at g5 -> g6 -> g7 ---
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g5_a, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g4_b,
        &machine_a,
        "starting-s",
        0xd520,
    )
    .await?;
    assert_eq!(s_g5_a.generation, AttachmentGeneration::try_from(5_u64)?);

    let due2 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s2, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g5_a,
        create_schedule_json(&s_g5_a.address, due2, 0xd524)?,
        0xd526,
    )
    .await?
    else {
        return Err("expected S2 Created".into());
    };
    let s2 = *s2;
    advance_keeping_links_alive(
        fixture,
        due2,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_2) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g5_a, &s2)
    )?;
    assert_run_dispatched_attachment(fixture, &start_2.run_id, "starting", &machine_a, 5).await?;

    // Bounce A(g5) -> B(g6) -> A(g7) back to the EXACT same (machine_a, enrollment_a, "starting-s")!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g6_b, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g5_a,
        &machine_b,
        "starting-b-6",
        0xd528,
    )
    .await?;
    let (s_g7_a, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g6_b,
        &machine_a,
        "starting-s",
        0xd52c,
    )
    .await?;
    assert_eq!(s_g7_a.generation, AttachmentGeneration::try_from(7_u64)?);

    // Delayed ABA TurnAccepted from the exact same physical tuple at g7 != dispatched g5 MUST be refused!
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_2,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd52e,
        )
        .await?,
        ScheduleRunReportResult::StaleAttempt {}
    );
    assert_run_dispatched_attachment(fixture, &start_2.run_id, "starting", &machine_a, 5).await?;

    // Same physical tuple at g7 != dispatched g5 MUST NOT redispatch a duplicate start!
    verify_fenced_starting_settles_unconfirmed(
        fixture,
        due2,
        &start_2.run_id,
        &machine_a,
        &mut sock_a,
        &machine_b,
        &mut sock_b,
    )
    .await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_2, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g7_a,
        json!({"kind": "runShow", "runId": start_2.run_id}),
        0xd530,
    )
    .await?
    else {
        return Err("expected A(g7) runShow for S2".into());
    };
    assert_eq!(run_2.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 3. Positive control: fresh occurrence on A(g7) accepted -> Running -> move -> idempotent replay + original holder finishes ---
    let due3 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s3, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g7_a,
        create_schedule_json(&s_g7_a.address, due3, 0xd534)?,
        0xd536,
    )
    .await?
    else {
        return Err("expected S3 Created".into());
    };
    let s3 = *s3;
    advance_keeping_links_alive(
        fixture,
        due3,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_3) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g7_a, &s3)
    )?;
    assert_run_dispatched_attachment(fixture, &start_3.run_id, "starting", &machine_a, 7).await?;
    let accepted_3_at = utc(fixture.now_seconds())?;
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at: accepted_3_at,
            },
            0xd538,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    // Move S: A(g7) -> B(g8) AFTER Running was already recorded!
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g8_b, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_b,
        &s_g7_a,
        &machine_b,
        "starting-b-8",
        0xd539,
    )
    .await?;
    // Original holder A's idempotent replay of TurnAccepted returns AlreadyRecorded, and TurnFinished succeeds!
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at: accepted_3_at,
            },
            0xd53b,
        )
        .await?,
        ScheduleRunReportResult::AlreadyRecorded {}
    );
    assert_eq!(
        report_schedule_outcome(
            &mut sock_a,
            &org,
            &start_3,
            ScheduleRunOutcome::finished(),
            0xd53a,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_3, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g8_b,
        json!({"kind": "runShow", "runId": start_3.run_id}),
        0xd53c,
    )
    .await?
    else {
        return Err("expected B(g8) runShow for S3".into());
    };
    assert_eq!(run_3.state(), ScheduleRunStateKind::Finished);

    // --- 4. Held recovery CapacityFull across move A(g9) -> B(g10): stays Starting, zero second start on B, settles to StartUnconfirmed ---
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let (s_g9_a, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner_sock,
        &mut sock_a,
        &s_g8_b,
        &machine_a,
        "starting-s",
        0xd540,
    )
    .await?;
    assert_eq!(s_g9_a.generation, AttachmentGeneration::try_from(9_u64)?);

    let due4 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s4, .. }) = schedule_command(
        &mut sock_a,
        &org,
        &s_g9_a,
        create_schedule_json(&s_g9_a.address, due4, 0xd542)?,
        0xd544,
    )
    .await?
    else {
        return Err("expected S4 Created".into());
    };
    let s4 = *s4;
    advance_keeping_links_alive(
        fixture,
        due4,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_4) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_a, &org, &machine_a, &s_g9_a, &s4)
    )?;
    assert_run_dispatched_attachment(fixture, &start_4.run_id, "starting", &machine_a, 9).await?;

    // Advance to the recovery mark so a recovery StartScheduleRun crosses A(g9)'s socket,
    // hold A's CapacityFull reply across a committed move A(g9) -> B(g10), then release it.
    advance_keeping_links_alive(
        fixture,
        due4 + 61,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let mut owner_sock = open_fresh_owner(fixture, &org).await?;
    let s_g10_b = {
        let alarm_fut = fixture.observe_due_alarm();
        tokio::pin!(alarm_fut);
        let (correlation_id, envelope) = {
            let recv_fut = receive_schedule_start(&mut sock_a, &org, &machine_a, &s_g9_a, &s4);
            tokio::pin!(recv_fut);
            tokio::select! {
                early = &mut alarm_fut => {
                    return Err(format!("S4 recovery alarm finished before StartScheduleRun crossed A: {early:?}").into());
                }
                received = &mut recv_fut => {
                    received?
                }
            }
        };
        assert_eq!(envelope.body.run_id, start_4.run_id);
        assert_eq!(envelope.body.attempt, start_4.attempt);
        let (moved, _) = reattach_and_bind_capturing(
            fixture,
            &mut owner_sock,
            &mut sock_b,
            &s_g9_a,
            &machine_b,
            "starting-b-10",
            0xd546,
        )
        .await?;
        reply_schedule_start(
            &mut sock_a,
            correlation_id,
            envelope,
            StartScheduleRunAdmission::CapacityFull,
        )
        .await?;
        alarm_fut.await?;
        moved
    };
    assert_eq!(s_g10_b.generation, AttachmentGeneration::try_from(10_u64)?);
    // Late CapacityFull from retired A(g9) MUST NOT transition Starting -> Retrying.
    assert_run_dispatched_attachment(fixture, &start_4.run_id, "starting", &machine_a, 9).await?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_no_pending_frames(&mut sock_b).await?;
    // At the 5-minute retry mark (where a buggy Retrying transition would dispatch to B)
    // and all subsequent recovery marks, ZERO actionable start may reach A or B.
    for mark in [due4 + FIVE_MINUTES, due4 + 481, due4 + 901] {
        advance_keeping_links_alive(
            fixture,
            mark,
            &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
        )
        .await?;
        fixture.observe_due_alarm().await?;
        assert_no_pending_frames(&mut sock_a).await?;
        assert_no_pending_frames(&mut sock_b).await?;
        assert_run_dispatched_attachment(fixture, &start_4.run_id, "starting", &machine_a, 9)
            .await?;
    }
    advance_keeping_links_alive(
        fixture,
        due4 + 956,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    fixture.observe_due_alarm().await?;
    assert_no_pending_frames(&mut sock_a).await?;
    assert_no_pending_frames(&mut sock_b).await?;
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_4, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g10_b,
        json!({"kind": "runShow", "runId": start_4.run_id}),
        0xd548,
    )
    .await?
    else {
        return Err("expected B(g10) runShow for S4".into());
    };
    assert_eq!(run_4.state(), ScheduleRunStateKind::StartUnconfirmed);

    // --- 5. Positive control: valid CapacityFull while attachment B(g10) is current retries and finishes ---
    let due5 = next_five_minute_mark(fixture.now_seconds());
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule: s5, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g10_b,
        create_schedule_json(&s_g10_b.address, due5, 0xd54a)?,
        0xd54c,
    )
    .await?
    else {
        return Err("expected S5 Created".into());
    };
    let s5 = *s5;
    advance_keeping_links_alive(
        fixture,
        due5,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_5_busy) = futures_util::try_join!(fixture.observe_due_alarm(), async {
        let (correlation_id, envelope) =
            receive_schedule_start(&mut sock_b, &org, &machine_b, &s_g10_b, &s5).await?;
        reply_schedule_start(
            &mut sock_b,
            correlation_id,
            envelope,
            StartScheduleRunAdmission::CapacityFull,
        )
        .await
    })?;
    assert_run_dispatched_attachment(fixture, &start_5_busy.run_id, "retrying", &machine_b, 10)
        .await?;
    advance_keeping_links_alive(
        fixture,
        due5 + FIVE_MINUTES,
        &mut [(&machine_a, &mut sock_a), (&machine_b, &mut sock_b)],
    )
    .await?;
    let ((), start_5_retry) = futures_util::try_join!(
        fixture.observe_due_alarm(),
        accept_schedule_start(&mut sock_b, &org, &machine_b, &s_g10_b, &s5)
    )?;
    assert_eq!(start_5_retry.run_id, start_5_busy.run_id);
    assert_eq!(start_5_retry.attempt.get(), 1);
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_5_retry,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at: utc(fixture.now_seconds())?,
            },
            0xd54e,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    assert_eq!(
        report_schedule_outcome(
            &mut sock_b,
            &org,
            &start_5_retry,
            ScheduleRunOutcome::finished(),
            0xd550,
        )
        .await?,
        ScheduleRunReportResult::Recorded {}
    );
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run: run_5, .. }) = schedule_command(
        &mut sock_b,
        &org,
        &s_g10_b,
        json!({"kind": "runShow", "runId": start_5_retry.run_id}),
        0xd552,
    )
    .await?
    else {
        return Err("expected B(g10) runShow for S5".into());
    };
    assert_eq!(run_5.state(), ScheduleRunStateKind::Finished);
    Ok(())
}
