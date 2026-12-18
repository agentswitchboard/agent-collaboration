//! The authority a queued prompt was admitted under, kept in its receipt so the check at effect
//! (R70) still has it after a restart (D35). Only identifiers and counters cross into the log:
//! never a ticket, a bearer or a secret.

use switchboard_session_log::{QueuedAuthority, QueuedTicket, QueuedWorkspace};
use switchboard_session_ports::{
    AdmittedTicketBinding, TicketAuthorityFloors, TicketFence, WorkspaceFence,
};
use switchboard_session_read_service::ReleaseFence;
use workspace_ids::TicketAuthoritySyncId;

/// What the queued receipt keeps of the fence the prompt was admitted under. The feed session
/// is not kept: it ends with the Router run that admitted the prompt.
pub(crate) fn queued_authority(fence: &ReleaseFence) -> QueuedAuthority {
    QueuedAuthority {
        person_id: fence.person_id.clone(),
        ticket: fence.ticket.as_ref().map(|ticket| QueuedTicket {
            organization_revision: ticket.floors.organization_revision,
            person_revision: ticket.floors.person_revision,
            signing_key_id: ticket.binding.kid.clone(),
            expires_at_ms: ticket.binding.expires_at_ms,
        }),
        workspaces: fence
            .workspaces
            .iter()
            .map(|workspace| QueuedWorkspace {
                workspace_id: workspace.workspace_id.clone(),
                workspace_auth_epoch: workspace.workspace_auth_epoch,
                allowance_generation: workspace.allowance_generation,
            })
            .collect(),
    }
}

/// The fence a prompt queued in an earlier Router run is checked under now: its kept values,
/// bound to the feed session ready now, so the ready session's revisions, removed keys and the
/// ticket's expiry all apply. `None` when the prompt was admitted under a ticket and no feed
/// session is ready: Central cannot be asked, so the prompt pauses rather than runs.
pub(crate) fn restored_fence(
    authority: &QueuedAuthority,
    ready_epoch: Option<TicketAuthoritySyncId>,
) -> Option<ReleaseFence> {
    let ticket = match (&authority.ticket, ready_epoch) {
        (None, _) => None,
        (Some(_), None) => return None,
        (Some(ticket), Some(feed_epoch)) => Some(TicketFence {
            floors: TicketAuthorityFloors {
                organization_revision: ticket.organization_revision,
                person_revision: ticket.person_revision,
            },
            binding: AdmittedTicketBinding {
                kid: ticket.signing_key_id.clone(),
                expires_at_ms: ticket.expires_at_ms,
                feed_epoch,
            },
        }),
    };
    Some(ReleaseFence {
        session: None,
        person_id: authority.person_id.clone(),
        ticket,
        workspaces: authority
            .workspaces
            .iter()
            .map(|workspace| WorkspaceFence {
                workspace_id: workspace.workspace_id.clone(),
                workspace_auth_epoch: workspace.workspace_auth_epoch,
                allowance_generation: workspace.allowance_generation,
            })
            .collect(),
    })
}

#[cfg(test)]
#[path = "queued_authority_test.rs"]
mod tests;
