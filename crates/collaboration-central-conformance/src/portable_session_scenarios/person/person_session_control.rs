//! Exercise Person Link state changes and the target Mac's synchronization signal.
use super::{
    super::{end_session, owner_witness::receive_person_result, send_machine_frame},
    BoundSession, Result, list, read_fixture_frame, send_person_call,
};
use central_link_protocol::{
    CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame, MacCall, MacCallReply,
    TypedCallResult, decode_text,
    person_link_rpc::{
        PersonCloseSessionRpc, PersonReopenSessionRpc, PersonSessionControlReply,
        PersonSessionTarget,
    },
    session_remote_ops_rpc::{ControlSessionReply, ControlSessionScope},
};
use fleet_identity_protocol::{EndSessionTarget, OrganizationId};
use fleet_rpc::Envelope;
use reqwest_websocket::{Message, WebSocket};
use workspace_ids::WorkspaceId;

fn target(
    org: &OrganizationId,
    ws: &WorkspaceId,
    session: &BoundSession,
) -> Envelope<OrganizationId, PersonSessionTarget> {
    Envelope {
        target: org.clone(),
        body: PersonSessionTarget {
            workspace_id: ws.clone(),
            address: session.address.clone(),
            central_session_id: session.central_session_id.clone(),
            attachment_generation: session.generation,
        },
    }
}

pub(super) async fn close_and_reopen(
    person: &mut WebSocket,
    machine: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    session: &BoundSession,
) -> Result<()> {
    let target = target(org, ws, session);
    assert_eq!(
        super::call_central::<PersonCloseSessionRpc>(
            machine,
            org.clone(),
            target.body.clone(),
            0xd4108
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        },
        "a machine link cannot act as a signed-in person",
    );
    let mut stale = target.clone();
    stale.body.attachment_generation =
        fleet_identity_protocol::AttachmentGeneration::try_from(2_u64)?;
    let correlation =
        send_person_call(person, PersonCloseSessionRpc::request(stale), 0xd4109).await?;
    let TypedCallResult::Answered { reply } =
        receive_person_result(person, &correlation, "stale target").await?
    else {
        return Err("missing stale attachment refusal".into());
    };
    assert_eq!(
        PersonCloseSessionRpc::take_reply(reply)
            .ok_or("wrong stale reply")?
            .body,
        PersonSessionControlReply::SessionNotFound {}
    );
    for (key, close) in [(0xd4100, true), (0xd4102, false)] {
        let request = if close {
            PersonCloseSessionRpc::request(target.clone())
        } else {
            PersonReopenSessionRpc::request(target.clone())
        };
        let correlation = send_person_call(person, request, key).await?;
        let Message::Text(text) = read_fixture_frame(machine, "session control signal")
            .await?
            .ok_or("Mac link closed before control")??
        else {
            return Err("expected a text control frame".into());
        };
        let LinkFrame::Data(DataFrame::CallMac {
            correlation_id,
            request,
        }) = decode_text(&text, FrameDirection::ToRouter)?
        else {
            return Err("missing Mac session control call".into());
        };
        let MacCall::ControlSession(control) = *request else {
            return Err("unexpected Mac call".into());
        };
        assert_eq!(control.target.machine_id, session.address.machine_id);
        assert_eq!(control.target.enrollment_id, session.enrollment_id);
        assert_eq!(
            control.body.scope,
            ControlSessionScope::Single {
                target_session_id: session.address.session_id.clone(),
                central_session_id: session.central_session_id.clone()
            }
        );
        confirm_saved_state(machine, org, session, close, key + 0x10).await?;
        send_machine_frame(
            machine,
            LinkFrame::Data(DataFrame::MacCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Answered {
                    reply: MacCallReply::ControlSession(Envelope {
                        target: control.target,
                        body: ControlSessionReply::Synced {},
                    }),
                }),
            }),
        )
        .await?;
        let TypedCallResult::Answered { reply } =
            receive_person_result(person, &correlation, "person session control").await?
        else {
            return Err("refused authorized session control".into());
        };
        let reply = if close {
            PersonCloseSessionRpc::take_reply(reply)
        } else {
            PersonReopenSessionRpc::take_reply(reply)
        }
        .ok_or("wrong session control reply")?;
        assert_eq!(&reply.target, org);
        assert_eq!(
            reply.body,
            PersonSessionControlReply::Saved {
                target_notified: true
            }
        );
        let page = list(person, org, None, None, 100, key + 1).await?;
        let current = page
            .sessions
            .iter()
            .find(|row| row.central_session_id == session.central_session_id)
            .ok_or("session disappeared after control")?;
        assert_eq!(current.closed_at.is_some(), close);
    }
    Ok(())
}

pub(super) async fn seal_and_refuse_reopen(
    person: &mut WebSocket,
    machine: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    session: &BoundSession,
) -> Result<()> {
    let target = target(org, ws, session);
    end_session(
        machine,
        org,
        EndSessionTarget::CentralId {
            session_id: session.central_session_id.clone(),
            attachment_generation: session.generation,
        },
        0xd4104,
    )
    .await?;
    let correlation =
        send_person_call(person, PersonReopenSessionRpc::request(target), 0xd4105).await?;
    let TypedCallResult::Answered { reply } =
        receive_person_result(person, &correlation, "sealed session").await?
    else {
        return Err("missing sealed session response".into());
    };
    assert_eq!(
        PersonReopenSessionRpc::take_reply(reply)
            .ok_or("wrong reopen reply")?
            .body,
        PersonSessionControlReply::SessionEnded {}
    );
    Ok(())
}

// The production Mac reads back Central's state before it acknowledges the signal.
async fn confirm_saved_state(
    machine: &mut WebSocket,
    org: &OrganizationId,
    session: &BoundSession,
    closed: bool,
    key: u32,
) -> Result<()> {
    use central_link_protocol::session_remote_ops_rpc::{
        MachineSessionControlState, ReadMachineSessionControlState,
        ReadMachineSessionControlStateRpc,
    };
    let state = super::call_central::<ReadMachineSessionControlStateRpc>(
        machine,
        org.clone(),
        ReadMachineSessionControlState::new(vec![session.central_session_id.clone()])?,
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = state else {
        return Err("control readback was refused".into());
    };
    let answer = ReadMachineSessionControlStateRpc::take_reply(reply)
        .ok_or("unexpected control readback")?;
    let [row] = answer.body.states.as_slice() else {
        return Err("expected one control state".into());
    };
    assert_eq!(row.central_session_id, session.central_session_id);
    assert!(matches!(
        (&row.state, closed),
        (MachineSessionControlState::Closed { .. }, true)
            | (MachineSessionControlState::Open { .. }, false)
    ));
    Ok(())
}

pub(super) async fn require_close_denied(
    person: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    session: &BoundSession,
    key: u32,
) -> Result<()> {
    let request = PersonCloseSessionRpc::request(target(org, ws, session));
    let correlation = send_person_call(person, request, key).await?;
    assert_eq!(
        receive_person_result(person, &correlation, "denied session control").await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    );
    Ok(())
}
