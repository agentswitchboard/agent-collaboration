#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Shared typed call and receipt drivers for approval scenarios.

use super::{
    ApprovalHolderTarget, ApprovalLinkFixture, ApprovalServiceTarget, CORRELATION, CentralLinkRpc,
    CorrelationId, DataFrame, DeliverEndingReply, DeliverEndingRequest, DeliverEndingRpc, Envelope,
    FIXTURE_DECIDER, Future, LinkFrame, MacCall, MacLinkRpc, OrganizationId, Raise,
    RaiseApprovalRpc, RaiseReceipt, RaiseReply, RegisterRunReply, RegisterRunRequest,
    RegisterRunRpc, Result, RouterRunId, SqlValue, Statement, StopApprovalRpc, StopReply,
    StopRequest, TokenRenewalResult, TypedCallResult, WebSocket,
};

pub async fn registered_waiting_request(
    fixture: &impl ApprovalLinkFixture,
) -> Result<(ApprovalHolderTarget, WebSocket, Raise)> {
    let target = fixture.target()?;
    let mut socket = fixture.connect().await?;
    assert_eq!(
        register_run(&mut socket, &target.organization_id, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    let provider =
        crate::approval_seed::bound_provider(&mut socket, &target.organization_id).await?;
    let request = crate::approval_seed::provider_ask(&target.router_run, &provider, 0)?;
    require_receipt(raise(&mut socket, &target.organization_id, request.clone()).await?)?;
    assert_eq!(
        read_request(fixture, &request).await?,
        [text("waiting"), SqlValue::Null]
    );
    Ok((target, socket, request))
}

pub async fn require_owed(fixture: &impl ApprovalLinkFixture, request: &Raise) -> Result<()> {
    assert_eq!(
        read_request(fixture, request).await?,
        [text("ended"), text("owed")]
    );
    Ok(())
}

pub async fn receive_fixture_decision(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    target: ApprovalHolderTarget,
    request: &Raise,
) -> Result<()> {
    receive_decision(
        fixture,
        socket,
        target,
        request,
        crate::approval_seed::seeded_decided(FIXTURE_DECIDER.parse()?)?,
    )
    .await
}

pub async fn receive_decision(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    target: ApprovalHolderTarget,
    request: &Raise,
    expected: approval_request_protocol::Ending,
) -> Result<()> {
    let offer = next_ending(socket, &target).await?;
    accept_fixture_decision(fixture, socket, target, request, expected, offer).await
}

pub async fn receive_decision_before(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    target: ApprovalHolderTarget,
    request: &Raise,
    expected: approval_request_protocol::Ending,
    unavailable: impl Future<Output = Result<()>>,
) -> Result<()> {
    let offer = next_ending_before(socket, &target, unavailable).await?;
    accept_fixture_decision(fixture, socket, target, request, expected, offer).await
}

pub(super) async fn accept_fixture_decision(
    fixture: &impl ApprovalLinkFixture,
    socket: &mut WebSocket,
    target: ApprovalHolderTarget,
    request: &Raise,
    expected: approval_request_protocol::Ending,
    (correlation, offered): (CorrelationId, DeliverEndingRequest),
) -> Result<()> {
    assert_eq!(offered.request_id(), request.request_id());
    assert_eq!(offered.contents_digest(), &request.contents_digest()?);
    assert_eq!(offered.into_ending(), expected);
    require_owed(fixture, request).await?;
    answer_ending(socket, target, correlation, DeliverEndingReply::Received {}).await?;
    observe_received(fixture, request).await
}

pub(crate) async fn observe_received(
    fixture: &impl ApprovalLinkFixture,
    request: &Raise,
) -> Result<()> {
    // The answer application runs outside the socket pump. Read from the owning
    // store while keeping the injected clock fixed.
    for _ in 0..128 {
        if read_request(fixture, request).await? == [text("ended"), text("received_by_holder")] {
            return Ok(());
        }
    }
    Err("the owning transaction did not apply Received".into())
}

pub async fn register_run(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    run: &RouterRunId,
) -> Result<RegisterRunReply> {
    answered(
        central_call::<RegisterRunRpc>(
            socket,
            organization,
            RegisterRunRequest {
                router_run: run.clone(),
            },
        )
        .await?,
    )
}

pub async fn raise(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    raise: Raise,
) -> Result<RaiseReply> {
    answered(central_call::<RaiseApprovalRpc>(socket, organization, raise).await?)
}

pub fn require_receipt(reply: RaiseReply) -> Result<RaiseReceipt> {
    let RaiseReply::Receipt { receipt } = reply else {
        return Err(format!("Raise did not return a receipt: {reply:?}").into());
    };
    Ok(receipt)
}

pub(crate) async fn stop(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: StopRequest,
) -> Result<TypedCallResult<StopReply>> {
    central_call::<StopApprovalRpc>(socket, organization, request).await
}

pub(crate) fn stop_request(raise: &Raise) -> Result<StopRequest> {
    Ok(StopRequest::Provider {
        request_id: raise.request_id().clone(),
        router_run: raise.router_run().clone(),
        contents_digest: raise.contents_digest()?,
        cause: approval_request_protocol::ProviderStopCause::TurnStopped,
    })
}

pub async fn next_ending(
    socket: &mut WebSocket,
    expected: &ApprovalHolderTarget,
) -> Result<(CorrelationId, DeliverEndingRequest)> {
    let frame = receive_expected_text(socket, "holder ending offer").await?;
    ending_frame(frame, expected)
}

pub(super) async fn next_ending_before(
    socket: &mut WebSocket,
    expected: &ApprovalHolderTarget,
    unavailable: impl Future<Output = Result<()>>,
) -> Result<(CorrelationId, DeliverEndingRequest)> {
    let frame =
        approval_socket_frames::receive_frame_before(socket, "holder ending offer", unavailable)
            .await?;
    ending_frame(frame, expected)
}

pub(crate) fn ending_frame(
    frame: LinkFrame,
    expected: &ApprovalHolderTarget,
) -> Result<(CorrelationId, DeliverEndingRequest)> {
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = frame
    else {
        return Err("expected a holder ending offer".into());
    };
    match *request {
        MacCall::DeliverEnding(envelope) if &envelope.target == expected => {
            Ok((correlation_id, envelope.body))
        }
        MacCall::DeliverEnding(_) => Err("ending did not target the admitted run".into()),
        MacCall::ApprovalNotice(_) => {
            Err("received a notice while expecting a holder ending".into())
        }
        MacCall::MacProbe(_)
        | MacCall::StartScheduleRun(_)
        | MacCall::ControlSession(_)
        | MacCall::PromptSession(_)
        | MacCall::StagePromptPart(_)
        | MacCall::ReadPromptPart(_)
        | MacCall::DeliverRemotePromptOutcome(_)
        | MacCall::CreateSession(_)
        | MacCall::ApplyMachineProfilePolicy(_)
        | MacCall::BeginMachineOnboarding(_)
        | MacCall::SubmitMachineOnboardingEnvelope(_)
        | MacCall::CancelMachineOnboarding(_)
        | MacCall::SyncWorkspaceExtensions(_)
        | MacCall::SessionAdmissionApproved(_) => {
            Err("received an unrelated call while expecting a holder ending".into())
        }
    }
}

pub async fn answer_ending(
    socket: &mut WebSocket,
    target: ApprovalHolderTarget,
    correlation_id: CorrelationId,
    body: DeliverEndingReply,
) -> Result<()> {
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered {
                reply: DeliverEndingRpc::reply(Envelope { target, body }),
            }),
        }),
    )
    .await
}

pub async fn heartbeat(socket: &mut WebSocket) -> Result<()> {
    heartbeat_with_reader(socket, receive_frame).await
}

async fn heartbeat_with_reader(
    socket: &mut WebSocket,
    mut read: impl AsyncFnMut(&mut WebSocket) -> Result<LinkFrame>,
) -> Result<()> {
    send_frame(socket, LinkFrame::Ping).await?;
    if read(socket).await? != LinkFrame::Pong {
        return Err("expected heartbeat with no intervening frame".into());
    }
    Ok(())
}

pub(crate) async fn renew(socket: &mut WebSocket, token: String) -> Result<()> {
    renew_with_reader(socket, token, receive_frame).await
}

pub(crate) async fn renew_with_reader(
    socket: &mut WebSocket,
    token: String,
    mut read: impl AsyncFnMut(&mut WebSocket) -> Result<LinkFrame>,
) -> Result<()> {
    let correlation: CorrelationId = CORRELATION.parse()?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::RenewMachineToken {
            correlation_id: correlation.clone(),
            token: token.try_into()?,
        }),
    )
    .await?;
    if !matches!(read(socket).await?, LinkFrame::Data(DataFrame::MachineTokenRenewal {
        correlation_id, result: TokenRenewalResult::Renewed { .. },
    }) if correlation_id == correlation)
    {
        return Err("fresh signed grant did not renew the fixture socket".into());
    }
    Ok(())
}

pub(crate) async fn central_call<R: CentralLinkRpc<Target = ApprovalServiceTarget>>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    body: R::Request,
) -> Result<TypedCallResult<R::Reply>> {
    let target = ApprovalServiceTarget {
        organization_id: organization.clone(),
    };
    let correlation: CorrelationId = CORRELATION.parse()?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(R::request(Envelope {
                target: target.clone(),
                body,
            })),
        }),
    )
    .await?;
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = receive_frame(socket).await?
    else {
        return Err("expected correlated Central approval reply".into());
    };
    if correlation_id != correlation {
        return Err("Central approval correlation differs".into());
    }
    match *result {
        TypedCallResult::Refused { reason } => Ok(TypedCallResult::Refused { reason }),
        TypedCallResult::Answered { reply } => {
            let envelope = R::take_reply(reply)
                .filter(|reply| reply.target == target)
                .ok_or("Central approval marker or target differs")?;
            Ok(TypedCallResult::Answered {
                reply: envelope.body,
            })
        }
    }
}

pub(super) fn answered<Reply>(result: TypedCallResult<Reply>) -> Result<Reply> {
    match result {
        TypedCallResult::Answered { reply } => Ok(reply),
        TypedCallResult::Refused { reason } => {
            Err(format!("expected service answer, got {reason:?}").into())
        }
    }
}

pub async fn read_request(
    fixture: &impl ApprovalLinkFixture,
    request: &Raise,
) -> Result<Vec<SqlValue>> {
    let records = fixture
        .read(Statement {
            sql: "SELECT record_state,delivery_state FROM approval_lifecycle_requests WHERE request_id=?",
            args: vec![text(request.request_id().as_str())],
        })
        .await?;
    match records.rows.as_slice() {
        [row] => Ok(row.clone()),
        _ => Err("expected exactly one durable approval row".into()),
    }
}

pub(crate) async fn snapshot(fixture: &impl ApprovalLinkFixture) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture
        .read(Statement {
            sql: "SELECT * FROM approval_lifecycle_requests ORDER BY request_id",
            args: vec![],
        })
        .await?
        .rows)
}

pub(super) fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

#[path = "mac_capability_scenarios.rs"]
mod mac_capability_scenarios;
pub use mac_capability_scenarios::{
    HolderRecoveryOrder, announce_mac_calls, capability_ending_recovery, exchange_direct_mail,
    require_duplicate_capabilities_close,
};
pub(crate) use mac_capability_scenarios::{
    MailSender, exchange_registered_mail, register_mail_sender,
};

#[path = "approval_socket_frames.rs"]
mod approval_socket_frames;
pub use approval_socket_frames::receive_frame;
pub(crate) use approval_socket_frames::send_frame;

pub(crate) use approval_socket_frames::receive_expected_text;
