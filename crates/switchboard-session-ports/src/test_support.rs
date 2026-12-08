//! Verified principals for other crates' tests. Enabled only by the `test-support` feature,
//! which appears only in dev-dependencies.

use std::collections::BTreeSet;

use workspace_ids::{PersonId, WorkspaceId};

use crate::authority_mint::{PrincipalMintError, VerifiedReadProof, mint_verified_principal};
use crate::read_principal::{
    AuthorizedWorkspaceGrant, TicketAuthorityFloors, VerifiedReadPrincipal,
    WorkspaceSessionPermission,
};

/// A read grant for one workspace at the given fences.
#[must_use]
pub fn read_grant(
    workspace_id: WorkspaceId,
    workspace_auth_epoch: u64,
    allowance_generation: u64,
) -> AuthorizedWorkspaceGrant {
    AuthorizedWorkspaceGrant {
        workspace_id,
        permissions: BTreeSet::from([WorkspaceSessionPermission::ReadSessions]),
        workspace_auth_epoch,
        allowance_generation,
    }
}

/// A person reading through a workspace ticket.
///
/// # Errors
///
/// Refuses grants that could not have been issued (none, a workspace twice, no permission).
pub fn workspace_ticket_reader(
    person_id: PersonId,
    floors: TicketAuthorityFloors,
    grants: Vec<AuthorizedWorkspaceGrant>,
) -> Result<VerifiedReadPrincipal, PrincipalMintError> {
    mint_verified_principal(
        person_id,
        VerifiedReadProof::WorkspaceTicket { floors, grants },
    )
}

/// The local owner of this Mac without a workspace ticket.
///
/// # Errors
///
/// None in practice: a local owner proof carries no grants to refuse.
pub fn local_owner_reader(
    person_id: PersonId,
) -> Result<VerifiedReadPrincipal, PrincipalMintError> {
    mint_verified_principal(person_id, VerifiedReadProof::LocalOwner)
}
