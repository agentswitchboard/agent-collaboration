//! Central issues a workspace-capability ticket to a signed-in person (`sessions/DEL-23`, R58).
//!
//! The grants are the workspaces where the person's membership grants `ReadSessions` and the
//! machine's allowance is active, read under the organization turn, each carrying the epoch and
//! generation it was read at; the ticket carries the organization and person Sign-in revisions.
//! A grant carries write as well as read where the membership's role also grants
//! `DriveSessions` (`mac-cutover/DEL-16`, D43): the Mac admits it as drive. A change committed
//! after the read is cut by the fences the receivers hold, so issuance needs no lock beyond the
//! custody's own guarded release.

use super::authority_reads::{read_machine_allowances, read_person_authority};
use super::custody_port::TicketCustodyPort;
use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssueMachineCapabilityTicketRefusal as Refusal,
    IssueMachineCapabilityTicketResult as Answer, IssuedMachineCapabilityTicket,
    MAX_WORKSPACES_PER_TICKET,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::{CentralStore, workspace_decode_error::corrupt};
use fleet_signin::{
    authorization_floor_store::{read_organization_floor, read_person_floor},
    revocation_log::AllowanceAuthorityState,
    ticket_authority::ticket_id_bytes,
};
use std::collections::{BTreeMap, BTreeSet};
use workspace_capability_ticket::{
    MAX_TICKET_TTL_MS, MAX_WORKSPACE_GRANTS, WorkspaceGrant, WorkspaceId as TicketWorkspaceId,
    WorkspacePermissions,
};
use workspace_ids::{PersonId, WorkspaceId};

use crate::ticket_key_custody::{MachineId, TicketIssuanceClaims, TicketKeyCustodyError};

const _: () = assert!(MAX_WORKSPACES_PER_TICKET as usize == MAX_WORKSPACE_GRANTS);

/// The claims a ticket would carry, decided from the store as it is now.
pub(crate) enum TicketScope {
    Claims(TicketIssuanceClaims, Vec<WorkspaceId>),
    Refused(Refusal),
}

fn refused(reason: Refusal) -> TicketScope {
    TicketScope::Refused(reason)
}

/// Decides the grants for `person` on `request.machine_id` at `now_ms`.
pub(crate) async fn decide_ticket_scope(
    host: &impl CentralStore,
    organization: &str,
    person: &PersonId,
    request: &IssueMachineCapabilityTicket,
    now_ms: u64,
) -> Result<TicketScope, StoreFailure> {
    let selection = match &request.workspace_ids {
        Some(selected) => {
            let unique: BTreeSet<_> = selected.iter().collect();
            if selected.is_empty()
                || selected.len() > MAX_WORKSPACE_GRANTS
                || unique.len() != selected.len()
            {
                return Ok(refused(Refusal::InvalidWorkspaceSelection {}));
            }
            Some(unique)
        }
        None => None,
    };
    let (Some(organization_floor), Some(person_floor)) = (
        read_organization_floor(host, organization).await?,
        read_person_floor(host, organization, person.as_str()).await?,
    ) else {
        return Ok(refused(Refusal::NoReadableWorkspace {}));
    };
    let allowances: BTreeMap<_, _> = read_machine_allowances(host, &request.machine_id)
        .await?
        .into_iter()
        .filter(|allowance| allowance.state == AllowanceAuthorityState::Active)
        .map(|allowance| (allowance.workspace_id.clone(), allowance))
        .collect();
    // Ordered by ticket byte order, which is the canonical text order of UUIDv7.
    let readable: BTreeMap<WorkspaceId, WorkspaceGrant> = read_person_authority(host, person)
        .await?
        .into_iter()
        .filter(|member| member.reads_sessions())
        .filter_map(|member| {
            let allowance = allowances.get(&member.workspace_id)?;
            Some((member, allowance.allowance_generation))
        })
        .map(|(member, allowance_generation)| {
            let bytes = ticket_id_bytes(member.workspace_id.as_str())
                .ok_or_else(|| corrupt("workspace_members.workspace_id"))?;
            Ok((
                member.workspace_id.clone(),
                WorkspaceGrant {
                    workspace_id: TicketWorkspaceId::from_bytes(bytes)
                        .map_err(|_| corrupt("workspace_members.workspace_id"))?,
                    permissions: if member.drives_sessions() {
                        WorkspacePermissions::ReadWrite
                    } else {
                        WorkspacePermissions::Read
                    },
                    workspace_auth_epoch: member.workspace_auth_epoch,
                    allowance_generation,
                },
            ))
        })
        .collect::<Result<_, StoreFailure>>()?;
    let granted: Vec<(WorkspaceId, WorkspaceGrant)> = match selection {
        Some(selected) => {
            if let Some(missing) = selected
                .iter()
                .find(|workspace| !readable.contains_key(**workspace))
            {
                return Ok(refused(Refusal::WorkspaceNotReadable {
                    workspace_id: (*missing).clone(),
                }));
            }
            readable
                .into_iter()
                .filter(|(workspace, _)| selected.contains(workspace))
                .collect()
        }
        None => {
            if readable.is_empty() {
                return Ok(refused(Refusal::NoReadableWorkspace {}));
            }
            if readable.len() > MAX_WORKSPACE_GRANTS {
                return Ok(refused(Refusal::WorkspaceScopeTooWide {
                    readable_count: u32::try_from(readable.len()).unwrap_or(u32::MAX),
                    max_per_ticket: MAX_WORKSPACES_PER_TICKET,
                }));
            }
            readable.into_iter().collect()
        }
    };
    let ids = |text: &str, field| ticket_id_bytes(text).ok_or_else(|| corrupt(field));
    let claims = TicketIssuanceClaims {
        person_id: workspace_capability_ticket::PersonId::from_bytes(ids(
            person.as_str(),
            "person_id",
        )?)
        .map_err(|_| corrupt("person_id"))?,
        machine_id: MachineId::from_bytes(ids(request.machine_id.as_str(), "machine_id")?)
            .map_err(|_| corrupt("machine_id"))?,
        issued_at_ms: now_ms,
        expires_at_ms: now_ms
            .checked_add(MAX_TICKET_TTL_MS)
            .ok_or_else(|| corrupt("ticket.expires_at"))?,
        organization_revision: organization_floor.revision.get(),
        person_revision: person_floor.revision.get(),
        grants: granted.iter().map(|(_, grant)| *grant).collect(),
    };
    Ok(TicketScope::Claims(
        claims,
        granted
            .into_iter()
            .map(|(workspace, _)| workspace)
            .collect(),
    ))
}

/// Issues the decided ticket, retrying once when the guarded release lost a race (Track 1 §5).
pub(crate) async fn issue_decided_ticket(
    custody: &dyn TicketCustodyPort,
    claims: TicketIssuanceClaims,
    workspaces: Vec<WorkspaceId>,
) -> Answer {
    let mut attempt = custody.issue(claims.clone()).await;
    if matches!(
        attempt,
        Err(TicketKeyCustodyError::IssuanceConflict | TicketKeyCustodyError::IssuanceExpired)
    ) {
        attempt = custody.issue(claims.clone()).await;
    }
    match attempt.map(|issued| {
        issued.kid.parse().map(|kid| IssuedMachineCapabilityTicket {
            token: issued.token,
            kid,
            expires_at_ms: claims.expires_at_ms,
            workspace_ids: workspaces,
        })
    }) {
        Ok(Ok(ticket)) => Answer::Issued { ticket },
        Ok(Err(_)) | Err(_) => Answer::Refused {
            reason: Refusal::IssuanceUnavailable {},
        },
    }
}
