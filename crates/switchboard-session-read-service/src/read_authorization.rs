//! Who may read what (D43, S14-02). Authorization runs before anything about the session other
//! than its workspace binding is looked at, and every failure is the same refusal.
//!
//! A session bound to a workspace is read only through a verified ticket that grants that
//! workspace `read_sessions`, at values the gate still holds; the local owner's loopback proof
//! never reaches it. A session bound to no workspace is read only by the verified local owner.

use switchboard_session_log::SearchReadScope;
use switchboard_session_ports::{
    AuthorizedWorkspaceGrant, ReadReach, TicketAuthorityFloors, VerifiedReadPrincipal,
    WorkspaceFence, WorkspaceSessionPermission, WorkspaceTicketAuthority,
};
use workspace_ids::{PersonId, WorkspaceId};

use crate::revocation_gate::{ReleaseFence, RevocationGate};

/// The fence a session read is released under, or `None` when the caller may not read it.
pub(crate) fn authorize_session(
    principal: &VerifiedReadPrincipal,
    session_workspace: Option<&WorkspaceId>,
    gate: &RevocationGate,
) -> Option<ReleaseFence> {
    authorize_session_for(
        principal,
        session_workspace,
        gate,
        &[WorkspaceSessionPermission::ReadSessions],
    )
}

/// The fence a call on a session is released under when the caller holds every one of
/// `needed` for the session's workspace (D43): read for reads, drive for commands, both for a
/// fork (R76). A session bound to no workspace is reached only by the verified local owner.
/// `None` for every other caller, alike, and when the gate no longer holds the authority.
#[must_use]
pub fn authorize_session_for(
    principal: &VerifiedReadPrincipal,
    session_workspace: Option<&WorkspaceId>,
    gate: &RevocationGate,
    needed: &[WorkspaceSessionPermission],
) -> Option<ReleaseFence> {
    let fence = match session_workspace {
        None => principal.is_local_owner().then(|| ReleaseFence {
            session: None,
            person_id: principal.person_id().clone(),
            ticket: None,
            workspaces: Vec::new(),
        })?,
        Some(workspace_id) => {
            let ticket = principal.workspace_ticket()?;
            let grant = ticket.grants().iter().find(|grant| {
                grant.workspace_id == *workspace_id
                    && needed
                        .iter()
                        .all(|permission| grant.permissions.contains(permission))
            })?;
            ReleaseFence {
                session: None,
                person_id: principal.person_id().clone(),
                ticket: Some(ticket.fence()),
                workspaces: vec![grant.fence()],
            }
        }
    };
    gate.holds(&fence).then_some(fence)
}

/// Everything a search result set is bound to. A continuation presented under any other
/// scope, a narrower renewed ticket included, is refused. The digest names the scope, not the
/// ticket: a renewed ticket with the same floors and grants continues, and each page is still
/// released under the presenting ticket's own key, expiry and feed session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SearchScopeDigest {
    pub(crate) side_lease: Option<workspace_ids::SideLeaseId>,
    person_id: PersonId,
    local_owner: bool,
    ticket_floors: Option<TicketAuthorityFloors>,
    /// Sorted by workspace.
    workspaces: Vec<WorkspaceFence>,
}

/// What a search may read, the fence its replies are released under, and its digest.
pub(crate) struct SearchAuthority {
    pub(crate) scope: SearchReadScope,
    pub(crate) fence: ReleaseFence,
    pub(crate) digest: SearchScopeDigest,
}

/// The search scope of a caller, or `None` when the gate no longer holds its ticket.
pub(crate) fn authorize_search(
    principal: &VerifiedReadPrincipal,
    gate: &RevocationGate,
) -> Option<SearchAuthority> {
    let ticket = principal.workspace_ticket();
    let mut workspaces: Vec<WorkspaceFence> = ticket
        .map(|ticket| {
            readable_grants(ticket.grants())
                .map(AuthorizedWorkspaceGrant::fence)
                .collect()
        })
        .unwrap_or_default();
    workspaces.sort_by(|left, right| left.workspace_id.cmp(&right.workspace_id));
    let workspace_ids: Vec<WorkspaceId> = workspaces
        .iter()
        .map(|fence| fence.workspace_id.clone())
        .collect();
    let scope = match principal.reach() {
        ReadReach::WorkspaceTicket(_) => SearchReadScope::Workspaces(workspace_ids),
        ReadReach::LocalOwner | ReadReach::LocalOwnerWithWorkspaceTicket(_) => {
            SearchReadScope::LocalOnlyAndWorkspaces(workspace_ids)
        }
    };
    let ticket_fence = (!workspaces.is_empty())
        .then(|| ticket.map(WorkspaceTicketAuthority::fence))
        .flatten();
    let ticket_floors = ticket_fence.as_ref().map(|ticket| ticket.floors);
    let fence = ReleaseFence {
        session: None,
        person_id: principal.person_id().clone(),
        ticket: ticket_fence,
        workspaces: workspaces.clone(),
    };
    if !gate.holds(&fence) {
        return None;
    }
    Some(SearchAuthority {
        scope,
        digest: SearchScopeDigest {
            side_lease: None,
            person_id: principal.person_id().clone(),
            local_owner: principal.is_local_owner(),
            ticket_floors,
            workspaces,
        },
        fence,
    })
}

fn readable_grants(
    grants: &[AuthorizedWorkspaceGrant],
) -> impl Iterator<Item = &AuthorizedWorkspaceGrant> {
    grants.iter().filter(|grant| {
        grant
            .permissions
            .contains(&WorkspaceSessionPermission::ReadSessions)
    })
}

#[cfg(test)]
#[path = "read_authorization_test.rs"]
mod tests;
