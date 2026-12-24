//! The organization Member's standing that the visibility scenarios set up
//! through the real paths: their person floor through the private sign-in
//! entry, and their workspace memberships through a manager's
//! `WorkspaceMembership` calls on the person link.

use super::super::{
    MEMBER, MEMBER_SUBJECT, NOW_SECONDS, approval_socket::exchange, fresh_request_id,
};
use super::edge_host::PersonLinkEdgeHost;
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    WorkspaceMembershipReply, WorkspaceMembershipRequest,
};
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_model::workspace_membership::WorkspaceRole;

const REVISIONS: &str = "/internal/organization-authorization-revisions";

/// One answered `workspaceMembership` call on a signed-in Person socket.
async fn membership_call(
    socket: &mut WebSocket,
    organization: &str,
    body: WorkspaceMembershipRequest,
    correlation: u32,
) -> Result<WorkspaceMembershipReply> {
    let correlation = format!("019f0000-0000-7000-8000-{correlation:012x}");
    let reply = exchange(
        socket,
        &correlation,
        "workspaceMembership",
        organization,
        &serde_json::to_value(body)?,
    )
    .await?;
    Ok(serde_json::from_slice(&reply.answer()?)?)
}

/// Installs the Member's active person floor (revision 1).
pub(super) async fn install_member_floor(host: &impl PersonLinkEdgeHost) -> Result<()> {
    let (status, body) = host
        .post(
            REVISIONS,
            &json!({"kind":"person","organizationId":host.organization(),"personId":MEMBER,
                "subjectId":MEMBER_SUBJECT,"revision":1,"state":"active"}),
        )
        .await?;
    if status != 200 {
        return Err(format!(
            "the member floor was refused: HTTP {status} {}",
            String::from_utf8_lossy(&body)
        )
        .into());
    }
    Ok(())
}

/// A workspace manager on `socket` adds the Member to `workspace` as an operator.
pub(super) async fn add_member_as_operator(
    socket: &mut WebSocket,
    organization: &str,
    workspace: &str,
    correlation: u32,
) -> Result<()> {
    add_member_as(
        socket,
        organization,
        workspace,
        WorkspaceRole::WorkspaceOperator,
        correlation,
    )
    .await
}

/// A workspace manager on `socket` adds the Member to `workspace` with `role`.
pub(super) async fn add_member_as(
    socket: &mut WebSocket,
    organization: &str,
    workspace: &str,
    role: WorkspaceRole,
    correlation: u32,
) -> Result<()> {
    let body = WorkspaceMembershipRequest::AddMember {
        operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
        workspace_id: workspace.parse()?,
        target_person_id: MEMBER.parse()?,
        role,
    };
    expect_member_role(
        membership_call(socket, organization, body, correlation).await?,
        workspace,
        role,
        "added to",
    )
}

/// A workspace manager on `socket` changes the Member's role in `workspace` to `role`.
#[cfg(feature = "ticket-authority-test-support")]
pub(super) async fn update_member_role(
    socket: &mut WebSocket,
    organization: &str,
    workspace: &str,
    role: WorkspaceRole,
    correlation: u32,
) -> Result<()> {
    let body = WorkspaceMembershipRequest::UpdateMemberRole {
        operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
        workspace_id: workspace.parse()?,
        target_person_id: MEMBER.parse()?,
        role,
    };
    expect_member_role(
        membership_call(socket, organization, body, correlation).await?,
        workspace,
        role,
        "moved to that role in",
    )
}

fn expect_member_role(
    reply: WorkspaceMembershipReply,
    workspace: &str,
    role: WorkspaceRole,
    change: &str,
) -> Result<()> {
    match reply {
        WorkspaceMembershipReply::Member { membership }
            if membership.person_id.as_str() == MEMBER
                && membership.workspace_id.as_str() == workspace
                && membership.role == role =>
        {
            Ok(())
        }
        other => {
            Err(format!("the member was not {change} {workspace} as {role:?}: {other:?}").into())
        }
    }
}

/// A workspace manager on `socket` removes the Member from `workspace`.
pub(super) async fn remove_member(
    socket: &mut WebSocket,
    organization: &str,
    workspace: &str,
    correlation: u32,
) -> Result<()> {
    let body = WorkspaceMembershipRequest::RemoveMember {
        operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
        workspace_id: workspace.parse()?,
        target_person_id: MEMBER.parse()?,
    };
    match membership_call(socket, organization, body, correlation).await? {
        WorkspaceMembershipReply::Removed {
            workspace_id,
            person_id,
        } if workspace_id.as_str() == workspace && person_id.as_str() == MEMBER => Ok(()),
        other => Err(format!("the member was not removed from {workspace}: {other:?}").into()),
    }
}
