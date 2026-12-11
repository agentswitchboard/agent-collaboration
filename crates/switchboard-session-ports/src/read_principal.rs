//! The verified caller of a session read, and the authority it was admitted under.
//!
//! A principal is made only through [`crate::authority_mint`], after its proof was checked.
//! The workspace architecture check limits that call to sign-in and the Host assembly.

use std::collections::BTreeSet;

use workspace_ids::{PersonId, TicketAuthoritySyncId, TicketSigningKeyId, WorkspaceId};

/// A permission a workspace grant carries for the sessions bound to that workspace.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum WorkspaceSessionPermission {
    ReadSessions,
    /// Prompt, steer, queue, interrupt, rename and fork the workspace's sessions (D43, M4).
    DriveSessions,
}

/// The ticket-wide authority floors. Advancing either invalidates every workspace on the ticket.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TicketAuthorityFloors {
    pub organization_revision: i64,
    pub person_revision: i64,
}

/// Which ticket a read was admitted under (`sessions/DEL-23`): the key that signed it, when it
/// expires, and the ticket authority feed session that admitted it. A release holds only while
/// that key is still published, the ticket has not expired on the injected clock, and the same
/// feed session is still the ready one.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AdmittedTicketBinding {
    pub kid: TicketSigningKeyId,
    pub expires_at_ms: u64,
    pub feed_epoch: TicketAuthoritySyncId,
}

/// Everything ticket-wide a read under a workspace ticket is released against.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct TicketFence {
    pub floors: TicketAuthorityFloors,
    pub binding: AdmittedTicketBinding,
}

/// One workspace a verified ticket lets the caller read, with the fences it was issued under.
/// Advancing the epoch or the allowance generation invalidates only this workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthorizedWorkspaceGrant {
    pub workspace_id: WorkspaceId,
    pub permissions: BTreeSet<WorkspaceSessionPermission>,
    pub workspace_auth_epoch: u64,
    pub allowance_generation: u64,
}

impl AuthorizedWorkspaceGrant {
    /// The per-workspace fence values captured for release checks.
    #[must_use]
    pub fn fence(&self) -> WorkspaceFence {
        WorkspaceFence {
            workspace_id: self.workspace_id.clone(),
            workspace_auth_epoch: self.workspace_auth_epoch,
            allowance_generation: self.allowance_generation,
        }
    }
}

/// A verified workspace ticket: its ticket-wide fence and its workspace grants.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceTicketAuthority {
    fence: TicketFence,
    grants: Vec<AuthorizedWorkspaceGrant>,
}

impl WorkspaceTicketAuthority {
    #[must_use]
    pub fn floors(&self) -> TicketAuthorityFloors {
        self.fence.floors
    }

    /// The ticket-wide values every release of a read under this ticket is checked against.
    #[must_use]
    pub fn fence(&self) -> TicketFence {
        self.fence.clone()
    }

    #[must_use]
    pub fn grants(&self) -> &[AuthorizedWorkspaceGrant] {
        &self.grants
    }

    pub(crate) fn new(fence: TicketFence, grants: Vec<AuthorizedWorkspaceGrant>) -> Self {
        Self { fence, grants }
    }
}

/// Which sessions a verified caller may reach.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadReach {
    /// A person's verified workspace ticket: only sessions bound to its granted workspaces.
    WorkspaceTicket(WorkspaceTicketAuthority),
    /// The verified local owner of this Mac: only sessions bound to no workspace.
    LocalOwner,
    /// The local owner presenting their own workspace ticket: sessions bound to no workspace,
    /// and sessions bound to the ticket's granted workspaces.
    LocalOwnerWithWorkspaceTicket(WorkspaceTicketAuthority),
}

/// A caller whose proof was checked before the read port is called. Its fields are private;
/// only [`crate::authority_mint::mint_verified_principal`] makes one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedReadPrincipal {
    person_id: PersonId,
    reach: ReadReach,
}

impl VerifiedReadPrincipal {
    pub(crate) fn new(person_id: PersonId, reach: ReadReach) -> Self {
        Self { person_id, reach }
    }

    #[must_use]
    pub fn person_id(&self) -> &PersonId {
        &self.person_id
    }

    #[must_use]
    pub fn reach(&self) -> &ReadReach {
        &self.reach
    }

    /// The verified workspace ticket, when the caller presented one.
    #[must_use]
    pub fn workspace_ticket(&self) -> Option<&WorkspaceTicketAuthority> {
        match &self.reach {
            ReadReach::WorkspaceTicket(ticket)
            | ReadReach::LocalOwnerWithWorkspaceTicket(ticket) => Some(ticket),
            ReadReach::LocalOwner => None,
        }
    }

    /// Whether the caller is the verified local owner of this Mac.
    #[must_use]
    pub fn is_local_owner(&self) -> bool {
        matches!(
            self.reach,
            ReadReach::LocalOwner | ReadReach::LocalOwnerWithWorkspaceTicket(_)
        )
    }

    /// The authorization captured at admission, for every release check of this call.
    #[must_use]
    pub fn revocation_fence(&self) -> RevocationFenceSnapshot {
        let ticket = self.workspace_ticket();
        RevocationFenceSnapshot {
            person_id: self.person_id.clone(),
            ticket: ticket.map(WorkspaceTicketAuthority::fence),
            workspaces: ticket
                .map(|ticket| {
                    ticket
                        .grants()
                        .iter()
                        .map(AuthorizedWorkspaceGrant::fence)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// The per-workspace fence values a release must still satisfy.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct WorkspaceFence {
    pub workspace_id: WorkspaceId,
    pub workspace_auth_epoch: u64,
    pub allowance_generation: u64,
}

/// The authorization captured when a read was admitted. Every reply and follow frame is
/// released only while all of these still hold, even if a fresher ticket arrived since.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevocationFenceSnapshot {
    pub person_id: PersonId,
    /// Absent for a local owner without a workspace ticket.
    pub ticket: Option<TicketFence>,
    pub workspaces: Vec<WorkspaceFence>,
}

#[cfg(test)]
#[path = "read_principal_test.rs"]
mod tests;
