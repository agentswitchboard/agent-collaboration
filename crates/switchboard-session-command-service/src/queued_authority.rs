//! The authority a queued prompt was admitted under, kept in its receipt so the check at effect
//! (R70) still has it after a restart (D35). Only identifiers and counters cross into the log:
//! never a ticket, a bearer or a secret.

use switchboard_session_log::{QueuedAuthority, QueuedTicket, QueuedWorkspace};
use switchboard_session_read_service::ReleaseFence;

/// What the queued receipt keeps of the fence the prompt was admitted under. The feed session
/// is not kept. A reconnect may replace it during the same Router run.
pub(crate) fn queued_authority(fence: &ReleaseFence) -> QueuedAuthority {
    QueuedAuthority {
        person_id: fence.person_id.clone(),
        ticket: fence.ticket.as_ref().map(|ticket| QueuedTicket {
            organization_revision: ticket.floors.organization_revision,
            person_revision: ticket.floors.person_revision,
            signing_key_id: ticket.binding.kid.clone(),
            // Kept readable for existing receipts. Waiting permission never uses expiry.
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

/// Capture the caller's grant before attempting a restore. Install the
/// renewals only if the explicit release is accepted and saved.
pub(crate) fn sender_renewals(
    fence: &ReleaseFence,
    entries: &[switchboard_session_log::WaitingEntry],
) -> Vec<(String, QueuedAuthority)> {
    let authority = queued_authority(fence);
    entries
        .iter()
        .filter(|entry| entry.authority.person_id == fence.person_id)
        .map(|entry| (entry.request_id.to_string(), authority.clone()))
        .collect()
}

#[cfg(test)]
#[path = "queued_authority_test.rs"]
mod tests;
