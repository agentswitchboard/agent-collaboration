//! The Organization Owner as a workspace witness (`workspace-collaboration/DEL-04`).
//!
//! The Owner authorizes a reattachment or records a decision only inside a
//! workspace they are an active member of. Like any Owner, the fixture Owner
//! gets there by adopting the workspace through `JoinWorkspaceAsOwner`
//! (DA-R11), never through a seeded row.
use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame, FrameDirection,
    LinkFrame, TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        WorkspaceMembershipReply, WorkspaceMembershipRequest, WorkspaceMembershipRpc,
    },
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use workspace_ids::WorkspaceId;

use super::{PortableSessionFixture, owner_with_fresh_2fa, uuid_key};
use crate::{ConformanceResult as Result, fixture_link_reader::read_fixture_frame};

/// Operation and correlation keys of the fixture Owner's adoption call.
const ADOPTION_OPERATION_KEY: u32 = 0x00ad_0001;
const ADOPTION_CORRELATION_KEY: u32 = 0x00ad_0002;

/// The fixture Owner adopts the fixture workspace on a short-lived socket.
pub async fn adopt_fixture_workspace(fixture: &impl PortableSessionFixture) -> Result<()> {
    let organization = fixture.organization_id()?;
    let mut socket = fixture
        .connect_person(
            &owner_with_fresh_2fa(&organization, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    join_as_owner(
        &mut socket,
        &organization,
        fixture.workspace_id()?,
        ADOPTION_OPERATION_KEY,
        ADOPTION_CORRELATION_KEY,
    )
    .await
}

/// The Owner adopts a workspace they were never added to (DA-R11).
pub async fn join_as_owner(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace_id: WorkspaceId,
    op_key: u32,
    corr_key: u32,
) -> Result<()> {
    let body = WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
        operation_id: uuid_key(op_key).parse()?,
        workspace_id,
    };
    match membership_call(socket, organization, body, corr_key).await? {
        WorkspaceMembershipReply::Member { .. } => Ok(()),
        other => Err(format!("expected the Owner to join, got {other:?}").into()),
    }
}

/// The caller leaves the workspace.
pub async fn leave_workspace(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace_id: WorkspaceId,
    op_key: u32,
    corr_key: u32,
) -> Result<()> {
    let body = WorkspaceMembershipRequest::LeaveWorkspace {
        operation_id: uuid_key(op_key).parse()?,
        workspace_id,
    };
    match membership_call(socket, organization, body, corr_key).await? {
        WorkspaceMembershipReply::Left { .. } => Ok(()),
        other => Err(format!("expected the caller to leave, got {other:?}").into()),
    }
}

/// One answered `WorkspaceMembership` call.
pub async fn membership_call(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    body: WorkspaceMembershipRequest,
    corr_key: u32,
) -> Result<WorkspaceMembershipReply> {
    let reply = call_person_rpc(
        socket,
        WorkspaceMembershipRpc::request(Envelope {
            target: organization.clone(),
            body,
        }),
        corr_key,
        "person workspace membership reply",
    )
    .await?;
    let envelope = WorkspaceMembershipRpc::take_reply(reply)
        .ok_or("unexpected central call reply variant for workspace membership")?;
    Ok(*envelope.body)
}

/// One answered Person call over a signed-in socket.
pub async fn call_person_rpc(
    socket: &mut WebSocket,
    request: CentralCall,
    corr_key: u32,
    label: &'static str,
) -> Result<CentralCallReply> {
    let correlation = send_person_call(socket, request, corr_key).await?;
    let result = receive_person_result(socket, &correlation, label).await?;
    let TypedCallResult::Answered { reply } = result else {
        return Err(format!("expected answered reply for {label}, got {result:?}").into());
    };
    Ok(reply)
}

/// Sends one Person call and returns its correlation, leaving it in flight.
pub async fn send_person_call(
    socket: &mut WebSocket,
    request: CentralCall,
    corr_key: u32,
) -> Result<CorrelationId> {
    let correlation: CorrelationId = uuid_key(corr_key).parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(request),
    });
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    Ok(correlation)
}

/// The next frame on a Person socket, which must answer `correlation`.
pub async fn receive_person_result(
    socket: &mut WebSocket,
    correlation: &CorrelationId,
    label: &'static str,
) -> Result<TypedCallResult<CentralCallReply>> {
    let next = read_fixture_frame(socket, label)
        .await?
        .ok_or_else(|| format!("person socket closed before {label}"))??;
    let Message::Text(wire) = next else {
        return Err(format!("expected text person reply for {label}, got {next:?}").into());
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(&wire, FrameDirection::ToRouter)?
    else {
        return Err(format!("unexpected person reply wire for {label}: {wire}").into());
    };
    if &correlation_id != correlation {
        return Err(format!("person correlation mismatch for {label}").into());
    }
    Ok(*result)
}
