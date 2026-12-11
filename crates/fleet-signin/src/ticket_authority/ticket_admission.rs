//! Admitting a workspace-capability ticket against a ready feed, and minting the read
//! principal it grants (`sessions/DEL-23`, R58).
//!
//! Order: the feed must be ready; the shared strict decoder, authority binding and key lookup
//! run with zero network fetch; the caller's ML-DSA-65 port checks the signature; then every
//! fence is checked against the feed as it is after the signature check. Ticket-wide revisions
//! cut every workspace; a workspace's epoch or allowance cuts only that workspace. A ticket newer
//! than the feed is refused as not yet applied (retryable); an older one is revoked.

use super::authority_ids::{ticket_id_text, wire_person};
use super::authority_table::TicketAuthorityTable;
use super::feed_receiver::TicketAuthorityFeed;
use fleet_runtime_ports::{MlDsa65Verification, SignatureValidity};
use std::collections::BTreeSet;
use switchboard_session_ports::authority_mint::{
    PrincipalMintError, VerifiedReadProof, mint_verified_principal,
};
use switchboard_session_ports::{
    AdmittedTicketBinding, AuthorizedWorkspaceGrant, RevocationFenceSnapshot,
    TicketAuthorityFloors, TicketFence, VerifiedReadPrincipal, WorkspaceSessionPermission,
};
use workspace_capability_ticket::{
    AuthorityContext, MachineId, MemberPersonLookup, OrganizationId, PendingTicketVerification,
    PersonId, SignatureCheckOutcome, TicketVerificationError, VerifiedWorkspaceCapabilityTicket,
};
use workspace_ids::{TicketSigningKeyId, WorkspaceId};

/// The authenticated authority the feed serves under (Track 1 §1.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeedBinding {
    /// The Router's machine-link feed: any member person it carries floors for.
    RouterMachine {
        organization: OrganizationId,
        machine: MachineId,
    },
    /// A daemon subscription: exactly one person, for one target machine.
    DaemonPerson {
        organization: OrganizationId,
        person: PersonId,
        target_machine: MachineId,
    },
}

/// Why a whole ticket is refused.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TicketAdmissionRefusal {
    #[error("the ticket authority feed is not ready")]
    AuthorityUnavailable,
    #[error(transparent)]
    Ticket(#[from] TicketVerificationError),
    #[error("the signature port could not check the ticket")]
    SignatureUnverifiable,
    #[error("the organization's revision moved past the ticket's")]
    OrganizationRevoked,
    #[error("the person's revision moved past the ticket's")]
    PersonRevoked,
    #[error("the ticket was issued under authority this feed has not applied yet")]
    NotYetApplied,
    #[error("no workspace on the ticket may be read now")]
    NoAdmissibleWorkspace {
        denied: Vec<(WorkspaceId, WorkspaceDenial)>,
    },
    #[error("the ticket cannot become a principal: {0}")]
    Mint(#[from] PrincipalMintError),
}

/// Why one workspace on an otherwise valid ticket is not admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceDenial {
    /// The person does not read it, or the machine is not allowed into it, now.
    NotInActiveScope,
    /// The person's epoch in the workspace moved past the ticket's.
    EpochAdvanced,
    /// The machine's allowance generation moved past the ticket's.
    AllowanceAdvanced,
    /// The ticket was issued under a newer epoch or generation than the feed has applied.
    NotYetApplied,
    /// The grant does not carry read.
    NotReadable,
}

/// A ticket admitted for at least one workspace. The principal's fence carries the admitting
/// key, the ticket's expiry and the feed session, so every release re-checks all three.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmittedTicket {
    pub principal: VerifiedReadPrincipal,
    pub denied: Vec<(WorkspaceId, WorkspaceDenial)>,
}

struct FeedPersons<'table>(&'table TicketAuthorityTable);

impl MemberPersonLookup for FeedPersons<'_> {
    fn has_person_floors(&self, person_id: PersonId) -> bool {
        wire_person(person_id).is_some_and(|person| self.0.person(&person).is_some())
    }
}

impl TicketAuthorityFeed {
    /// Decodes and binds the ticket and finds its key, before any signature check.
    ///
    /// # Errors
    ///
    /// The feed is not ready, or the ticket fails the strict decoder or authority binding.
    pub fn prepare_admission(
        &self,
        binding: &FeedBinding,
        encoded_token: &[u8],
        now_ms: u64,
    ) -> Result<PendingTicketVerification, TicketAdmissionRefusal> {
        let table = self
            .ready_table()
            .ok_or(TicketAdmissionRefusal::AuthorityUnavailable)?;
        let key_set = table
            .key_set()
            .map_err(|_| TicketAdmissionRefusal::AuthorityUnavailable)?;
        let persons = FeedPersons(table);
        let authority = match *binding {
            FeedBinding::RouterMachine {
                organization,
                machine,
            } => AuthorityContext::for_router(organization, machine, &persons, &key_set),
            FeedBinding::DaemonPerson {
                organization,
                person,
                target_machine,
            } => AuthorityContext::for_daemon(organization, person, target_machine, &key_set),
        };
        Ok(workspace_capability_ticket::prepare_ticket_verification(
            encoded_token,
            &authority,
            now_ms,
        )?)
    }

    /// Checks every fence of a signature-verified ticket against the feed as it is now, and
    /// mints the principal for the workspaces that hold.
    ///
    /// # Errors
    ///
    /// See [`TicketAdmissionRefusal`].
    pub fn complete_admission(
        &self,
        ticket: &VerifiedWorkspaceCapabilityTicket,
    ) -> Result<AdmittedTicket, TicketAdmissionRefusal> {
        let (Some(table), Some(feed_epoch)) = (self.ready_table(), self.ready_epoch()) else {
            return Err(TicketAdmissionRefusal::AuthorityUnavailable);
        };
        // A key retired or revoked while the signature was checked no longer admits.
        let key_set = table
            .key_set()
            .map_err(|_| TicketAdmissionRefusal::AuthorityUnavailable)?;
        let key = key_set
            .get(ticket.kid())
            .ok_or(TicketVerificationError::UnknownKeyId)?;
        if !key.is_usable_for_ticket(ticket.body().algorithm()) {
            return Err(TicketVerificationError::KeyNotUsable.into());
        }
        let person =
            wire_person(ticket.person_id()).ok_or(TicketVerificationError::MalformedTicket)?;
        let organization = table
            .organization()
            .ok_or(TicketAdmissionRefusal::OrganizationRevoked)?;
        check_revision(
            ticket.organization_revision(),
            organization.revision,
            organization.admits,
            TicketAdmissionRefusal::OrganizationRevoked,
        )?;
        let person_floor = table
            .person(&person)
            .ok_or(TicketAdmissionRefusal::PersonRevoked)?;
        check_revision(
            ticket.person_revision(),
            person_floor.revision,
            person_floor.admits,
            TicketAdmissionRefusal::PersonRevoked,
        )?;
        let mut granted = Vec::new();
        let mut denied = Vec::new();
        for grant in ticket.grants() {
            let workspace = ticket_id_text(grant.workspace_id.as_bytes())
                .and_then(|text| text.parse::<WorkspaceId>().ok())
                .ok_or(TicketVerificationError::MalformedTicket)?;
            match workspace_denial(table, &person, &workspace, grant) {
                Some(denial) => denied.push((workspace, denial)),
                None => granted.push(AuthorizedWorkspaceGrant {
                    workspace_id: workspace,
                    permissions: session_permissions(grant.permissions),
                    workspace_auth_epoch: grant.workspace_auth_epoch,
                    allowance_generation: grant.allowance_generation,
                }),
            }
        }
        if granted.is_empty() {
            return Err(TicketAdmissionRefusal::NoAdmissibleWorkspace { denied });
        }
        let kid = ticket_id_text(ticket.kid().as_bytes())
            .and_then(|text| text.parse::<TicketSigningKeyId>().ok())
            .ok_or(TicketVerificationError::MalformedTicket)?;
        let principal = mint_verified_principal(
            person,
            VerifiedReadProof::WorkspaceTicket {
                ticket: TicketFence {
                    floors: TicketAuthorityFloors {
                        organization_revision: ticket.organization_revision(),
                        person_revision: ticket.person_revision(),
                    },
                    binding: AdmittedTicketBinding {
                        kid,
                        expires_at_ms: ticket.expires_at_ms(),
                        feed_epoch: feed_epoch.clone(),
                    },
                },
                grants: granted,
            },
        )?;
        Ok(AdmittedTicket { principal, denied })
    }

    /// Whether a read admitted under `fence` may still be answered at `now_ms` (read from the
    /// caller's injected clock): the feed is ready on the same session that admitted it, the
    /// signing key is still published, the ticket has not expired, and no value the read was
    /// admitted under has moved past it or stopped admitting.
    #[must_use]
    pub fn holds(&self, fence: &RevocationFenceSnapshot, now_ms: u64) -> bool {
        let (Some(table), Some(epoch)) = (self.ready_table(), self.ready_epoch()) else {
            return false;
        };
        let ticket_holds = fence.ticket.as_ref().is_none_or(|ticket| {
            let (floors, binding) = (ticket.floors, &ticket.binding);
            binding.feed_epoch == *epoch
                && now_ms < binding.expires_at_ms
                && table.publishes_key(&binding.kid)
                && table.organization().is_some_and(|current| {
                    current.admits && current.revision <= floors.organization_revision
                })
                && table.person(&fence.person_id).is_some_and(|current| {
                    current.admits && current.revision <= floors.person_revision
                })
        });
        ticket_holds
            && fence.workspaces.iter().all(|workspace| {
                table
                    .membership(&fence.person_id, &workspace.workspace_id)
                    .is_some_and(|current| {
                        current.reads_sessions
                            && current.workspace_auth_epoch <= workspace.workspace_auth_epoch
                    })
                    && table
                        .allowance(&workspace.workspace_id)
                        .is_some_and(|current| {
                            current.active
                                && current.allowance_generation <= workspace.allowance_generation
                        })
            })
    }
}

fn check_revision(
    ticket: i64,
    current: i64,
    admits: bool,
    revoked: TicketAdmissionRefusal,
) -> Result<(), TicketAdmissionRefusal> {
    if !admits || ticket < current {
        Err(revoked)
    } else if ticket > current {
        Err(TicketAdmissionRefusal::NotYetApplied)
    } else {
        Ok(())
    }
}

/// What an admitted grant lets its bearer do with the workspace's sessions (D43, R58): read,
/// which admission already required, and drive as well when the grant carries write. Every
/// workspace role that reads sessions also drives them (`WorkspaceRole::permissions`).
fn session_permissions(
    permissions: workspace_capability_ticket::WorkspacePermissions,
) -> BTreeSet<WorkspaceSessionPermission> {
    let mut granted = BTreeSet::from([WorkspaceSessionPermission::ReadSessions]);
    if permissions.allows_write() {
        granted.insert(WorkspaceSessionPermission::DriveSessions);
    }
    granted
}

fn workspace_denial(
    table: &TicketAuthorityTable,
    person: &workspace_ids::PersonId,
    workspace: &WorkspaceId,
    grant: &workspace_capability_ticket::WorkspaceGrant,
) -> Option<WorkspaceDenial> {
    if !grant.permissions.allows_read() {
        return Some(WorkspaceDenial::NotReadable);
    }
    let (Some(membership), Some(allowance)) = (
        table.membership(person, workspace),
        table.allowance(workspace),
    ) else {
        return Some(WorkspaceDenial::NotInActiveScope);
    };
    if grant.workspace_auth_epoch < membership.workspace_auth_epoch {
        return Some(WorkspaceDenial::EpochAdvanced);
    }
    if grant.allowance_generation < allowance.allowance_generation {
        return Some(WorkspaceDenial::AllowanceAdvanced);
    }
    if grant.workspace_auth_epoch > membership.workspace_auth_epoch
        || grant.allowance_generation > allowance.allowance_generation
    {
        return Some(WorkspaceDenial::NotYetApplied);
    }
    if !membership.reads_sessions || !allowance.active {
        return Some(WorkspaceDenial::NotInActiveScope);
    }
    None
}

/// Checks a prepared ticket's ML-DSA-65 signature through the host's verification port.
///
/// # Errors
///
/// An invalid signature, or a port that could not check it.
pub async fn verify_ticket_signature<Verifier: MlDsa65Verification>(
    pending: PendingTicketVerification,
    verifier: &Verifier,
) -> Result<VerifiedWorkspaceCapabilityTicket, TicketAdmissionRefusal> {
    let validity = verifier
        .verify_ml_dsa_65(
            pending.public_key(),
            pending.signed_message(),
            pending.signature(),
        )
        .await
        .map_err(|_| TicketAdmissionRefusal::SignatureUnverifiable)?;
    let outcome = match validity {
        SignatureValidity::Valid => SignatureCheckOutcome::Valid,
        SignatureValidity::Invalid => SignatureCheckOutcome::Invalid,
    };
    Ok(pending.finish(outcome)?)
}

#[cfg(test)]
#[path = "ticket_admission_test.rs"]
mod tests;
