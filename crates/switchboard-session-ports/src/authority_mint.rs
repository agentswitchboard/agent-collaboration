//! The one constructor of [`VerifiedReadPrincipal`].
//!
//! This crate holds types only and cannot check a signature or a socket peer itself. The
//! workspace architecture check therefore limits calls to [`mint_verified_principal`] to the
//! crates that verify proofs (`fleet-signin`) and assemble the Router (`codex-router-host`),
//! plus this crate's own `test-support` fixtures used from dev tests. It does not claim a
//! compiler seal against crates outside the workspace.

use std::collections::BTreeSet;

use workspace_ids::{PersonId, WorkspaceId};

use crate::read_principal::{
    AuthorizedWorkspaceGrant, ReadReach, TicketAuthorityFloors, VerifiedReadPrincipal,
    WorkspaceTicketAuthority,
};

/// The proof the minting crate has already verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VerifiedReadProof {
    /// A person's workspace capability ticket.
    WorkspaceTicket {
        floors: TicketAuthorityFloors,
        grants: Vec<AuthorizedWorkspaceGrant>,
    },
    /// The local owner proof issued over this Mac's peer-authenticated host socket.
    LocalOwner,
    /// The local owner proof together with that same owner's workspace capability ticket.
    LocalOwnerWithWorkspaceTicket {
        floors: TicketAuthorityFloors,
        grants: Vec<AuthorizedWorkspaceGrant>,
    },
}

/// The mint refuses a ticket that could not have been issued.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PrincipalMintError {
    #[error("a workspace ticket must grant at least one workspace")]
    NoWorkspaceGrant,
    #[error("workspace {0} is granted more than once")]
    DuplicateWorkspaceGrant(WorkspaceId),
    #[error("workspace {0} is granted with no permission")]
    EmptyPermissions(WorkspaceId),
}

/// Makes a principal from a proof the caller of this function has verified.
///
/// # Errors
///
/// Refuses a ticket with no grants, a workspace granted twice, or a grant with no permission.
pub fn mint_verified_principal(
    person_id: PersonId,
    proof: VerifiedReadProof,
) -> Result<VerifiedReadPrincipal, PrincipalMintError> {
    let reach = match proof {
        VerifiedReadProof::WorkspaceTicket { floors, grants } => {
            ReadReach::WorkspaceTicket(checked_ticket(floors, grants)?)
        }
        VerifiedReadProof::LocalOwner => ReadReach::LocalOwner,
        VerifiedReadProof::LocalOwnerWithWorkspaceTicket { floors, grants } => {
            ReadReach::LocalOwnerWithWorkspaceTicket(checked_ticket(floors, grants)?)
        }
    };
    Ok(VerifiedReadPrincipal::new(person_id, reach))
}

fn checked_ticket(
    floors: TicketAuthorityFloors,
    grants: Vec<AuthorizedWorkspaceGrant>,
) -> Result<WorkspaceTicketAuthority, PrincipalMintError> {
    if grants.is_empty() {
        return Err(PrincipalMintError::NoWorkspaceGrant);
    }
    let mut seen = BTreeSet::new();
    for grant in &grants {
        if !seen.insert(&grant.workspace_id) {
            return Err(PrincipalMintError::DuplicateWorkspaceGrant(
                grant.workspace_id.clone(),
            ));
        }
        if grant.permissions.is_empty() {
            return Err(PrincipalMintError::EmptyPermissions(
                grant.workspace_id.clone(),
            ));
        }
    }
    Ok(WorkspaceTicketAuthority::new(floors, grants))
}
