//! Shared Proof 4 (killed between commit and answer -> replay gives same end) and
//! Proof 5 (1,000 owed endings including large ~100 KiB answers across link loss after page 3).

use std::{collections::BTreeSet, time::Instant};

use approval_request_protocol::{
    Answer, ApprovalSessionCall, CancelReason, DecideApprovalAsSessionReply,
    DecideApprovalAsSessionRequest, DeliverEndingReply, DeliverEndingRequest, Description, Ending,
    HolderEnding, Label, OfferedOptionId, PrivateEnding, ProviderHolder, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldAnswer, QuestionFieldId, QuestionFields,
    QuestionOffer, Raise, RegisterRunReply, RouterRunId,
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, MacCall,
    approval_rpc::{DecideApprovalAsSessionRpc, RaiseApprovalRpc},
    session_lifecycle_rpc::EndFleetSessionRpc,
};
use fleet_identity_protocol::EndFleetSessionReply;
use fleet_rpc::Envelope;
use reqwest_websocket::CloseCode;

use super::{
    connect_deliver_ending_only, count_sql, operation_id_for, pipeline_central_calls,
    request_id_for,
};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{
        ApprovalLinkFixture, EnrollmentLoginEnd, answer_ending, next_ending, provider_ask,
        receive_frame, register_run, require_receipt, send_frame,
    },
    approval_seed::create_bound,
    session_link_scenarios::{answer as session_answer, call as session_call, end},
};

/// Proof 4 (killed between commit and answer): replaying the exact same end call after
/// reconnect / DO eviction returns the same end with identical settled rows.
pub async fn killed_between_commit_and_answer_replays_same_end(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session_a, _) = create_bound(&mut socket, organization, 20, None).await?;
    let (session_b, _) = create_bound(&mut socket, organization, 21, None).await?;

    // 100 open requests on session_a (13 pages of 8), then end session_a, evict/reconnect,
    // and replay EndFleetSession -> same Settled reply.
    let mut a_raises = Vec::with_capacity(100);
    for ordinal in 0..100_u16 {
        a_raises.push(provider_ask(&target.router_run, &session_a, ordinal)?);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x3001, a_raises)
            .await?
    {
        require_receipt(reply)?;
    }
    let EndFleetSessionReply::Settled {
        central_session_id,
        address,
        settlement,
    } = session_answer::<EndFleetSessionRpc>(
        session_call::<EndFleetSessionRpc>(&mut socket, organization, end(session_a.clone()))
            .await?,
        organization,
    )?
    else {
        return Err("first EndFleetSession did not return Settled".into());
    };
    socket.close(CloseCode::Normal, None).await?;
    fixture.reopen_after_clock_rollback().await?;

    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let replayed_end = session_answer::<EndFleetSessionRpc>(
        session_call::<EndFleetSessionRpc>(&mut socket, organization, end(session_a.clone()))
            .await?,
        organization,
    )?;
    assert_eq!(
        replayed_end,
        EndFleetSessionReply::AlreadySettled {
            central_session_id,
            address,
            settlement,
        }
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );

    // 100 open requests on session_b (13 pages of 8), replace run_1 -> run_2, evict/reconnect,
    // and replay RegisterRun(run_2) -> same Registered reply.
    let mut b_raises = Vec::with_capacity(100);
    for ordinal in 100..200_u16 {
        b_raises.push(provider_ask(&target.router_run, &session_b, ordinal)?);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x3002, b_raises)
            .await?
    {
        require_receipt(reply)?;
    }
    socket.close(CloseCode::Normal, None).await?;

    let replacement: RouterRunId = "019f0000-0000-7000-8000-000000005488".parse()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &replacement).await?,
        RegisterRunReply::Registered {}
    );
    socket.close(CloseCode::Normal, None).await?;
    fixture.reopen_after_clock_rollback().await?;

    let mut socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut socket, organization, &replacement).await?,
        RegisterRunReply::Registered {}
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='closed_without_receipt'"
        )
        .await?,
        200
    );

    // 100 open requests on run_2, end enrollment, evict, replay end_enrollment -> same end.
    let mut c_raises = Vec::with_capacity(100);
    for ordinal in 200..300_u16 {
        c_raises.push(provider_ask(&replacement, &session_b, ordinal)?);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x3003, c_raises)
            .await?
    {
        require_receipt(reply)?;
    }
    socket.close(CloseCode::Normal, None).await?;
    fixture
        .end_enrollment_through_login(EnrollmentLoginEnd::Revoke)
        .await?;
    fixture.reopen_after_clock_rollback().await?;
    match fixture
        .end_enrollment_through_login(EnrollmentLoginEnd::Revoke)
        .await
    {
        Err(error) if error.to_string().contains("enrollment was not revoked") => {}
        other => {
            return Err(format!(
                "replayed enrollment revoke should report AlreadyEnded (no second revoke), got: {other:?}"
            )
            .into());
        }
    }
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='closed_without_receipt'"
        )
        .await?,
        300
    );
    Ok(())
}

/// Proof 5 (both live hosts): 1,000 owed endings including large ~100 KiB question answers;
/// link drops after 3 pages (24 confirmed endings), then reconnect delivers every remaining
/// owed ending cleanly without re-offering confirmed ones.
pub async fn reconnect_1000_owed_endings_with_large_answers_and_mid_link_loss(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    const TOTAL: usize = 1_000;
    const LARGE_COUNT: usize = 16;
    const LARGE_BYTES: usize = 100 * 1024;
    const FIRST_LEG_PAGES: usize = 3 * 8; // 24

    let target = fixture.target()?;
    let organization = &target.organization_id;

    // Setup without DeliverEnding capability so all 1,000 decided endings remain owed.
    let mut setup_socket = fixture.connect_without_capabilities().await?;
    assert_eq!(
        register_run(&mut setup_socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (parent_id, parent_secret) =
        create_bound(&mut setup_socket, organization, 30, None).await?;
    let (child_id, _) = create_bound(
        &mut setup_socket,
        organization,
        31,
        Some((&parent_id, parent_secret.clone())),
    )
    .await?;

    let large_text = "A".repeat(LARGE_BYTES);
    let mut raises = Vec::with_capacity(TOTAL);
    let mut decides = Vec::with_capacity(TOTAL);
    let mut large_ids = BTreeSet::new();
    for ordinal in 0..u32::try_from(TOTAL)? {
        let req_id = request_id_for(0x4000, ordinal)?;
        let is_large = usize::try_from(ordinal)? < LARGE_COUNT;
        let raise = if is_large {
            large_ids.insert(req_id.clone());
            Raise::ProviderQuestion {
                request_id: req_id.clone(),
                holder: ProviderHolder {
                    session_id: child_id.clone(),
                    router_run: target.router_run.clone(),
                },
                offer: QuestionOffer::new(
                    Description::new("Large reconnect question")?,
                    QuestionFields::new(vec![QuestionField::Text {
                        field_id: QuestionFieldId::new(1)?,
                        label: Label::new("Answer")?,
                        description: None,
                        required: true,
                    }])?,
                )?,
            }
        } else {
            provider_ask(&target.router_run, &child_id, u16::try_from(ordinal)?)?
        };
        let actual_id = raise.request_id().clone();
        raises.push(raise);
        let value = if is_large {
            Answer::Question {
                answer: QuestionAnswer::answered(vec![QuestionFieldAnswer {
                    field_id: QuestionFieldId::new(1)?,
                    value: QuestionAnswerValue::Text {
                        value: large_text.clone(),
                    },
                }])?,
            }
        } else {
            Answer::Approval {
                option_id: OfferedOptionId::new(1)?,
            }
        };
        decides.push(ApprovalSessionCall {
            session_id: parent_id.clone(),
            secret: parent_secret.clone(),
            input: DecideApprovalAsSessionRequest {
                request_id: actual_id,
                operation_id: operation_id_for(0x4100, ordinal)?,
                value,
            },
        });
    }

    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut setup_socket, organization, 0x4200, raises)
            .await?
    {
        require_receipt(reply)?;
    }
    for reply in pipeline_central_calls::<DecideApprovalAsSessionRpc>(
        &mut setup_socket,
        organization,
        0x4300,
        decides,
    )
    .await?
    {
        assert!(matches!(
            reply,
            DecideApprovalAsSessionReply::SavedDecision { .. }
        ));
    }
    setup_socket.close(CloseCode::Normal, None).await?;
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
        )
        .await?,
        i64::try_from(TOTAL)?
    );

    // Reconnect #1: receive & confirm the first 24 (3 pages of 8), then await the 25th
    // offer as a causal barrier proving pages 1..3 committed received_by_holder before
    // dropping the link without answering page 4.
    let mut leg1_socket = connect_deliver_ending_only(fixture).await?;
    assert_eq!(
        register_run(&mut leg1_socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let mut confirmed_leg1 = BTreeSet::new();
    let mut large_verified = 0_usize;
    for _ in 0..FIRST_LEG_PAGES {
        let (cid, offered) = next_ending(&mut leg1_socket, &target).await?;
        let id = offered.request_id().clone();
        if large_ids.contains(&id) {
            verify_large_answer(&offered, LARGE_BYTES)?;
            large_verified += 1;
        }
        assert!(confirmed_leg1.insert(id));
        answer_ending(
            &mut leg1_socket,
            target.clone(),
            cid,
            DeliverEndingReply::Received {},
        )
        .await?;
    }
    let (_, page4_first) = next_ending(&mut leg1_socket, &target).await?;
    assert!(!confirmed_leg1.contains(page4_first.request_id()));
    for _ in 0..2048 {
        if count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'",
        )
        .await?
            == i64::try_from(FIRST_LEG_PAGES)?
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    leg1_socket.close(CloseCode::Normal, None).await?;
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'",
        )
        .await?,
        i64::try_from(FIRST_LEG_PAGES)?
    );

    // Reconnect #2: receive & confirm every remaining owed ending.
    let mut leg2_socket = connect_deliver_ending_only(fixture).await?;
    assert_eq!(
        register_run(&mut leg2_socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let remaining = TOTAL - confirmed_leg1.len();
    let mut confirmed_leg2 = BTreeSet::new();
    for _ in 0..remaining {
        let (cid, offered) = next_ending(&mut leg2_socket, &target).await?;
        let id = offered.request_id().clone();
        assert!(
            !confirmed_leg1.contains(&id),
            "already-confirmed ending {id} was re-offered after reconnect"
        );
        assert!(
            confirmed_leg2.insert(id.clone()),
            "duplicate ending {id} offered on reconnect"
        );
        if large_ids.contains(&id) {
            verify_large_answer(&offered, LARGE_BYTES)?;
            large_verified += 1;
        }
        answer_ending(
            &mut leg2_socket,
            target.clone(),
            cid,
            DeliverEndingReply::Received {},
        )
        .await?;
    }
    for _ in 0..2048 {
        if count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'",
        )
        .await?
            == 0
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(confirmed_leg1.len() + confirmed_leg2.len(), TOTAL);
    assert_eq!(large_verified, LARGE_COUNT);
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
        )
        .await?,
        i64::try_from(TOTAL)?
    );
    leg2_socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

fn verify_large_answer(offered: &DeliverEndingRequest, expected_bytes: usize) -> Result<()> {
    match offered.ending() {
        PrivateEnding::ProviderQuestion {
            ending:
                HolderEnding::Decided {
                    answer: QuestionAnswer::Answered { fields },
                    ..
                },
        } => {
            let [field] = fields.as_slice() else {
                return Err("expected one field in large answer".into());
            };
            let QuestionAnswerValue::Text { value } = &field.value else {
                return Err("expected text field in large answer".into());
            };
            if value.len() != expected_bytes {
                return Err(format!(
                    "expected {expected_bytes} bytes in large answer, got {}",
                    value.len()
                )
                .into());
            }
            Ok(())
        }
        other => Err(format!("expected large question ending, got {other:?}").into()),
    }
}

/// Finding 4 (both live hosts): `count` open requests on a live link with capabilities;
/// ending the session delivers every ending exactly once with none left owed.
/// Returns `(rpc_ms, drain_ms)` so Proof 3 can also report session-end timings with capabilities.
pub async fn session_end_live_link_delivers_all_once(
    fixture: &impl ApprovalLinkFixture,
    count: usize,
) -> Result<(f64, f64)> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut socket, organization, 61, None).await?;

    let mut raises = Vec::with_capacity(count);
    let mut expected_ids = BTreeSet::new();
    for ordinal in 0..u16::try_from(count)? {
        let raise = provider_ask(&target.router_run, &session, ordinal)?;
        expected_ids.insert(raise.request_id().clone());
        raises.push(raise);
    }
    for reply in
        pipeline_central_calls::<RaiseApprovalRpc>(&mut socket, organization, 0x5600, raises)
            .await?
    {
        require_receipt(reply)?;
    }

    let end_cid: CorrelationId = "019f0000-0000-7000-8000-0000000056ff".parse()?;
    let started = Instant::now();
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: end_cid.clone(),
            request: Box::new(EndFleetSessionRpc::request(Envelope {
                target: organization.clone(),
                body: end(session),
            })),
        }),
    )
    .await?;

    let mut end_replied = false;
    let mut rpc_ms = 0.0_f64;
    let mut seen = BTreeSet::new();
    while !end_replied || seen.len() < count {
        let frame = receive_frame(&mut socket).await?;
        match frame {
            LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result,
            }) if correlation_id == end_cid => {
                let ended = session_answer::<EndFleetSessionRpc>(*result, organization)?;
                assert!(matches!(ended, EndFleetSessionReply::Settled { .. }));
                rpc_ms = started.elapsed().as_secs_f64() * 1_000.0;
                end_replied = true;
            }
            LinkFrame::Data(DataFrame::CallMac {
                correlation_id,
                request,
            }) => {
                let MacCall::DeliverEnding(envelope) = *request else {
                    return Err(format!(
                        "expected DeliverEnding during session end, got {request:?}"
                    )
                    .into());
                };
                if envelope.target != target {
                    return Err("DeliverEnding target mismatch during live session end".into());
                }
                let id = envelope.body.request_id().clone();
                assert_eq!(
                    envelope.body.into_ending(),
                    Ending::Cancelled {
                        reason: CancelReason::SessionEnded {},
                    }
                );
                assert!(
                    seen.insert(id.clone()),
                    "ending {id} was delivered more than once during live session end"
                );
                answer_ending(
                    &mut socket,
                    target.clone(),
                    correlation_id,
                    DeliverEndingReply::Received {},
                )
                .await?;
            }
            other => {
                return Err(format!("unexpected frame during live session end: {other:?}").into());
            }
        }
    }
    let drain_ms = started.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(seen, expected_ids);

    for _ in 0..2048 {
        if count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'",
        )
        .await?
            == 0
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'"
        )
        .await?,
        0
    );
    assert_eq!(
        count_sql(
            fixture,
            "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
        )
        .await?,
        i64::try_from(count)?
    );
    socket.close(CloseCode::Normal, None).await?;
    Ok((rpc_ms, drain_ms))
}

/// Finding 4 (both live hosts): 1,000 open requests, Mac takes endings on the live link.
pub async fn session_end_1000_live_link_delivers_all_once(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let _ = session_end_live_link_delivers_all_once(fixture, 1_000).await?;
    Ok(())
}
