//! The same live-link observations run on the native host and on the compiled Worker.
use super::{
    MACHINE_B, MachineHandle, PortableSessionFixture, call_central, connect_ready_machine,
    install_owner_and_member_floors, owner_with_fresh_2fa, register_ordinary, send_machine_frame,
    uuid_key,
};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{heartbeat, receive_frame},
    s4a_wake_rpc_scenarios::{next_mark_outside_look_ahead, send},
    session_link_scenarios::{answer, end},
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, MacCall, MacCallKind, MacCallReply,
    MachineChangeNoticeReply, MachineChangeTopic, TypedCallResult,
    keep_warm_rpc::{
        KeepWarmAnswer, KeepWarmCallRequest, KeepWarmCommandRpc, KeepWarmOperation,
        KeepWarmPolicyWire, KeepWarmResult, KeepWarmScopeWire,
    },
    session_lifecycle_rpc::{CloseSessionRpc, EndFleetSessionRpc, ReopenSessionRpc},
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use fleet_identity_protocol::{
    CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget, EndFleetSessionReply,
    HarnessKind, OrganizationId, ReopenFleetSession, ReopenFleetSessionReply, ReopenSessionTarget,
    SessionCloseCaller,
};
use fleet_rpc::Envelope;
use reqwest_websocket::{CloseCode, WebSocket};
use workspace_model::s4a_wake_wire::{WakeAnswer, WakeResult};

fn checked_notice(
    frame: LinkFrame,
    org: &OrganizationId,
    mac: &MachineHandle,
    topic: &MachineChangeTopic,
) -> Result<LinkFrame> {
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = frame
    else {
        return Err("expected a machine change call".into());
    };
    let MacCall::MachineChangeNotice(call) = *request else {
        return Err("unexpected Mac call kind".into());
    };
    if &call.target.organization_id != org
        || call.target.machine_id != mac.machine_id
        || call.target.enrollment_id != mac.enrollment_id
        || &call.body.topic != topic
    {
        return Err(
            "change notice has a different organization, machine, enrollment or topic".into(),
        );
    }
    Ok(LinkFrame::Data(DataFrame::MacCallReply {
        correlation_id,
        result: Box::new(TypedCallResult::Answered {
            reply: MacCallReply::machine_change_notice(
                call.target,
                MachineChangeNoticeReply::Received {},
            ),
        }),
    }))
}

/// The reply and post-commit push can arrive in either order. Hold the push
/// acknowledgement until the caller has observed any other recipients.
async fn mutation<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    org: &OrganizationId,
    mac: &MachineHandle,
    body: R::Request,
    topic: &MachineChangeTopic,
    key: u32,
) -> Result<(R::Reply, LinkFrame)> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(R::request(Envelope {
                target: org.clone(),
                body,
            })),
        }),
    )
    .await?;
    let first = receive_frame(socket).await?;
    let second = receive_frame(socket).await?;
    let (reply, push) = if matches!(first, LinkFrame::Data(DataFrame::CallMac { .. })) {
        (second, first)
    } else {
        (first, second)
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = reply
    else {
        return Err("missing committed call reply".into());
    };
    if correlation_id != correlation {
        return Err("reply did not correlate to mutation".into());
    }
    Ok((
        answer::<R>(*result, org)?,
        checked_notice(push, org, mac, topic)?,
    ))
}

pub async fn fan_out_and_control(fixture: &impl PortableSessionFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let mac = fixture.machine_a()?;
    let other = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xe801), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut person = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    heartbeat(&mut person).await?;
    let capabilities = [MacCallKind::MachineChangeNotice];
    let mut first = connect_ready_machine(fixture, &mac, &capabilities).await?;
    let mut second = connect_ready_machine(fixture, &other, &capabilities).await?;
    let session = register_ordinary(
        &mut first,
        &org,
        &fixture.workspace_id()?,
        &mac,
        "policy-writer",
        0xe802,
    )
    .await?;
    let reader = register_ordinary(
        &mut second,
        &org,
        &fixture.workspace_id()?,
        &other,
        "policy-reader",
        0xe803,
    )
    .await?;
    let policy = MachineChangeTopic::KeepWarmPolicy {
        workspace_id: None,
        session_id: None,
    };
    let (policy_reply, ack) = mutation::<KeepWarmCommandRpc>(
        &mut first,
        &org,
        &mac,
        KeepWarmCallRequest::Session {
            session_id: session.central_session_id.clone(),
            secret: session.secret.clone(),
            operation: KeepWarmOperation::Set {
                scope: KeepWarmScopeWire::Org { id: org.clone() },
                harness: HarnessKind::Codex,
                model: None,
                policy: KeepWarmPolicyWire::Disabled {},
            },
        },
        &policy,
        0xe804,
    )
    .await?;
    if !matches!(
        policy_reply.result,
        KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set { .. }
        }
    ) {
        return Err("organization policy was not set".into());
    }
    let other_ack = checked_notice(receive_frame(&mut second).await?, &org, &other, &policy)?;
    heartbeat(&mut person).await?;
    send_machine_frame(&mut second, other_ack).await?;
    send_machine_frame(&mut first, ack).await?;
    // A writes a policy for a session attached to B. A must see just its own reply.
    for (key, operation) in [
        (
            0xe808,
            KeepWarmOperation::Set {
                scope: KeepWarmScopeWire::Session {
                    id: reader.central_session_id.clone(),
                },
                harness: HarnessKind::Codex,
                model: None,
                policy: KeepWarmPolicyWire::Disabled {},
            },
        ),
        (
            0xe809,
            KeepWarmOperation::Clear {
                scope: KeepWarmScopeWire::Session {
                    id: reader.central_session_id.clone(),
                },
                harness: HarnessKind::Codex,
                model: None,
            },
        ),
    ] {
        let reply = call_central::<KeepWarmCommandRpc>(
            &mut first,
            org.clone(),
            KeepWarmCallRequest::Session {
                session_id: session.central_session_id.clone(),
                secret: session.secret.clone(),
                operation,
            },
            key,
        )
        .await?;
        let result = answer::<KeepWarmCommandRpc>(reply, &org)?.result;
        if !matches!(
            result,
            KeepWarmResult::Answered {
                answer: KeepWarmAnswer::Set { .. } | KeepWarmAnswer::Cleared { cleared: true }
            }
        ) {
            return Err("session override did not commit".into());
        }
        let ack = checked_notice(
            receive_frame(&mut second).await?,
            &org,
            &other,
            &MachineChangeTopic::KeepWarmPolicy {
                workspace_id: None,
                session_id: Some(reader.central_session_id.clone()),
            },
        )?;
        send_machine_frame(&mut second, ack).await?;
        heartbeat(&mut first).await?;
    }
    let id = session.central_session_id;
    let topic = MachineChangeTopic::SessionControlChanged {
        session_id: Some(id.clone()),
    };
    let (closed, ack) = mutation::<CloseSessionRpc>(
        &mut first,
        &org,
        &mac,
        CloseFleetSession {
            caller: SessionCloseCaller::RouterOperator {},
            target: CloseSessionTarget::CentralId {
                session_id: id.clone(),
                attachment_generation: session.generation,
            },
        },
        &topic,
        0xe805,
    )
    .await?;
    if !matches!(closed, CloseFleetSessionReply::Closed { .. }) {
        return Err("session was not closed".into());
    }
    send_machine_frame(&mut first, ack).await?;
    let (reopened, ack) = mutation::<ReopenSessionRpc>(
        &mut first,
        &org,
        &mac,
        ReopenFleetSession {
            caller: SessionCloseCaller::RouterOperator {},
            target: ReopenSessionTarget::CentralId {
                session_id: id.clone(),
                attachment_generation: session.generation,
            },
        },
        &topic,
        0xe806,
    )
    .await?;
    if !matches!(reopened, ReopenFleetSessionReply::Reopened { .. }) {
        return Err("session was not reopened".into());
    }
    send_machine_frame(&mut first, ack).await?;
    let (ended, ack) =
        mutation::<EndFleetSessionRpc>(&mut first, &org, &mac, end(id), &topic, 0xe807).await?;
    if !matches!(ended, EndFleetSessionReply::Settled { .. }) {
        return Err("session was not ended".into());
    }
    send_machine_frame(&mut first, ack).await?;
    heartbeat(&mut first).await?;
    heartbeat(&mut second).await?;
    first.close(CloseCode::Normal, None).await?;
    second.close(CloseCode::Normal, None).await?;
    person.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn alarm_push(
    fixture: &impl PortableSessionFixture,
    before_alarm: impl AsyncFn() -> Result<()>,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let mac = fixture.machine_a()?;
    let mut socket =
        connect_ready_machine(fixture, &mac, &[MacCallKind::MachineChangeNotice]).await?;
    let session = register_ordinary(
        &mut socket,
        &org,
        &fixture.workspace_id()?,
        &mac,
        "alarm-watcher",
        0xe811,
    )
    .await?;
    let due = next_mark_outside_look_ahead(fixture.now_seconds());
    let command = WakeSessionCall {
        session_id: session.central_session_id,
        secret: session.secret,
        input: serde_json::from_value(send(&session.address, due)?)?,
    };
    let reply = call_central::<WakeCommandRpc>(&mut socket, org.clone(), command, 0xe812).await?;
    let WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) =
        answer::<WakeCommandRpc>(reply, &org)?.result
    else {
        return Err("wake was not created".into());
    };
    fixture
        .advance(u64::try_from(due - fixture.now_seconds())?)
        .await?;
    before_alarm().await?;
    fixture.observe_due_alarm().await?;
    let first = receive_frame(&mut socket).await?;
    let second = receive_frame(&mut socket).await?;
    let (offer, notice) = if matches!(first, LinkFrame::Data(DataFrame::Deliver { .. })) {
        (first, second)
    } else {
        (second, first)
    };
    let LinkFrame::Data(DataFrame::Deliver { message, .. }) = offer else {
        return Err("missing wake delivery".into());
    };
    let central_link_protocol::DeliveryMessage::System(record) = message.as_ref() else {
        return Err("unexpected delivery sender".into());
    };
    if !matches!(&record.body, workspace_model::central_mail::MessageBody::Wake {wake_id:offered,..} if *offered == wake_id)
    {
        return Err("alarm delivered a different wake".into());
    }
    let ack = checked_notice(
        notice,
        &org,
        &mac,
        &MachineChangeTopic::WakeChanged { wake_id },
    )?;
    send_machine_frame(&mut socket, ack).await?;
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
