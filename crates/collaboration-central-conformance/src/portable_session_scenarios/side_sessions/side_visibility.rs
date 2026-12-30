//! One real registration and two promotions. Only the stored visibility flag changes.
use super::{BoundSession, OrganizationId, Result, WebSocket, call_central, list};
use central_link_protocol::{
    CentralLinkRpc, TypedCallResult, session_lifecycle_rpc::PromoteEphemeralSessionRpc,
};
use fleet_identity_protocol::{PromoteEphemeralSession, PromoteEphemeralSessionReply as Reply};

pub(super) async fn check(
    member: &mut WebSocket,
    machine: &mut WebSocket,
    org: &OrganizationId,
    parent: &BoundSession,
    side: &BoundSession,
) -> Result<()> {
    let hidden = list(member, org, Some("Bravo"), None, 1, 0xd2270).await?;
    let page = list(member, org, None, None, 1, 0xd2271).await?;
    if !hidden.sessions.is_empty()
        || hidden.next.is_some()
        || page.next.is_some()
        || !matches!(page.sessions.as_slice(),[row] if row.central_session_id==parent.central_session_id)
    {
        return Err("a hidden session affected the person list".into());
    }
    for (id, expected) in [
        (0xd2272, Reply::Promoted {}),
        (0xd2273, Reply::AlreadyPromoted {}),
    ] {
        let result = call_central::<PromoteEphemeralSessionRpc>(
            machine,
            org.clone(),
            PromoteEphemeralSession {
                session_id: side.central_session_id.clone(),
                agent_session_id: side.address.session_id.clone(),
                attachment_generation: side.generation,
            },
            id,
        )
        .await?;
        let TypedCallResult::Answered { reply } = result else {
            return Err("side promotion did not answer".into());
        };
        if PromoteEphemeralSessionRpc::take_reply(reply)
            .ok_or("missing promotion reply")?
            .body
            != expected
        {
            return Err("wrong promotion result".into());
        }
    }
    let listed = list(member, org, Some("Bravo"), None, 1, 0xd2274).await?;
    if !matches!(listed.sessions.as_slice(),[row] if row.central_session_id==side.central_session_id && row.read_address==side.address)
    {
        return Err("promotion lost the side session's address".into());
    }
    Ok(())
}
