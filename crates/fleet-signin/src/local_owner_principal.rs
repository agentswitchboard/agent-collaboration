//! The session read principals a verified local owner proof grants (`mac-cutover/DEL-15`).
//!
//! Sign-in verifies the proof and the ticket, so it alone mints these (BD5). A proof by itself
//! is the local owner: sessions bound to no workspace. With a ticket, it is the local owner
//! reading their own workspaces too, and only when the ticket's person is the proof's enrolled
//! owner: a different person's ticket never rides on the owner's proof.

use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_ports::authority_mint::{
    PrincipalMintError, VerifiedReadProof, mint_verified_principal,
};

use crate::local_owner_proof::VerifiedLocalOwnerProof;
use crate::ticket_authority::AdmittedTicket;

/// Why a verified proof does not grant the principal asked for.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LocalOwnerPrincipalRefusal {
    #[error("the workspace ticket belongs to someone other than the enrolled owner")]
    TicketPersonIsNotTheOwner,
    #[error("the admitted ticket carries no workspace authority")]
    TicketWithoutWorkspaces,
    #[error(transparent)]
    Mint(#[from] PrincipalMintError),
}

impl VerifiedLocalOwnerProof {
    /// The local owner, reading only sessions bound to no workspace.
    ///
    /// # Errors
    ///
    /// None in practice: a local owner principal has no grants to check.
    pub fn local_owner_principal(
        &self,
    ) -> Result<VerifiedReadPrincipal, LocalOwnerPrincipalRefusal> {
        Ok(mint_verified_principal(
            self.enrolled_owner_person_id.clone(),
            VerifiedReadProof::LocalOwner,
        )?)
    }

    /// The local owner presenting their own admitted workspace ticket.
    ///
    /// # Errors
    ///
    /// The ticket's person is not this proof's enrolled owner, or it carries no workspace.
    pub fn local_owner_with_ticket_principal(
        &self,
        ticket: &AdmittedTicket,
    ) -> Result<VerifiedReadPrincipal, LocalOwnerPrincipalRefusal> {
        if ticket.principal.person_id() != &self.enrolled_owner_person_id {
            return Err(LocalOwnerPrincipalRefusal::TicketPersonIsNotTheOwner);
        }
        let authority = ticket
            .principal
            .workspace_ticket()
            .ok_or(LocalOwnerPrincipalRefusal::TicketWithoutWorkspaces)?;
        Ok(mint_verified_principal(
            self.enrolled_owner_person_id.clone(),
            VerifiedReadProof::LocalOwnerWithWorkspaceTicket {
                ticket: authority.fence(),
                grants: authority.grants().to_vec(),
            },
        )?)
    }
}

#[cfg(test)]
#[path = "local_owner_principal_test.rs"]
mod tests;
