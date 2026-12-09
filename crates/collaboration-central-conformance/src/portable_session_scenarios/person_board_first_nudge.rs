//! `workspaces-boards-and-nudge/DEL-BN-1` R2.2: a member whose very first
//! write is a nudge has no person actor yet, and the nudge mints it.
use central_link_protocol::{
    DeliveryMessage, ReceiptKind,
    person_link_rpc::{
        PersonDirectNudgeReply, WorkspaceMembershipReply, WorkspaceMembershipRequest,
    },
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::WorkspaceId;
use workspace_model::{central_mail::MessageSender, workspace_membership::WorkspaceRole};

use super::{
    BoundSession, PortableSessionFixture,
    owner_witness::membership_call,
    person_board_calls::{nudge, person_actor},
    receive_delivery, send_receipt, utc, uuid_key,
};
use crate::{ConformanceResult as Result, signin_fixtures::Person};

/// A third person joins the workspace and nudges `agent` before writing
/// anything else: the nudge is delivered from the actor it minted.
pub async fn first_write_is_a_nudge(
    fixture: &impl PortableSessionFixture,
    owner_socket: &mut WebSocket,
    agent_socket: &mut WebSocket,
    org: &OrganizationId,
    ws: &WorkspaceId,
    agent: &BoundSession,
) -> Result<()> {
    let nudger = Person::second_member(org.as_str(), fixture.now_seconds())?;
    fixture
        .publish_floors(
            nudger.organization_revision,
            &nudger.id,
            nudger.revision,
            "active",
        )
        .await
        .map_err(|error| format!("publishing the nudger's floors: {error}"))?;
    let added = membership_call(
        owner_socket,
        org,
        WorkspaceMembershipRequest::AddMember {
            operation_id: uuid_key(0xb_00a2).parse()?,
            workspace_id: ws.clone(),
            target_person_id: nudger.id.parse()?,
            role: WorkspaceRole::WorkspaceManager,
        },
        0xb_00a3,
    )
    .await
    .map_err(|error| format!("adding the nudger: {error}"))?;
    if !matches!(added, WorkspaceMembershipReply::Member { .. }) {
        return Err(format!("expected the nudger to join, got {added:?}").into());
    }
    if person_actor(fixture, &nudger.id).await?.is_some() {
        return Err("the nudger had an actor before writing anything".into());
    }
    let mut socket = fixture
        .connect_person(&nudger, 300, 600)
        .await
        .map_err(|error| format!("connecting the nudger: {error}"))?;
    let delivered = nudge(
        &mut socket,
        org,
        ws,
        &agent.address,
        0xb_00a4,
        "First words",
        0xb_00a5,
    )
    .await?;
    let PersonDirectNudgeReply::Delivered { message_id } = delivered else {
        return Err(format!("a nudge-first write was not delivered: {delivered:?}").into());
    };
    let actor = person_actor(fixture, &nudger.id)
        .await?
        .ok_or("a nudge-first write minted no person actor")?;
    let (message, generation) = receive_delivery(agent_socket)
        .await
        .map_err(|error| format!("the nudge-first offer: {error}"))?;
    let DeliveryMessage::Direct(offer) = *message else {
        return Err(format!("expected the first nudge as a direct offer, got {message:?}").into());
    };
    if offer.message_id != message_id || offer.sender != MessageSender::Actor(actor) {
        return Err(format!("the nudge-first offer arrived as {offer:?}").into());
    }
    let arrived_at = utc(fixture.now_seconds())?;
    send_receipt(
        agent_socket,
        &message_id,
        ReceiptKind::Delivered { arrived_at },
        generation,
        0xb_00a6,
    )
    .await?;
    Ok(())
}
