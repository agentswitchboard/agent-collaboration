//! What the ticket scenario expects a feed to have pushed and a ticket to have admitted.

use crate::ConformanceResult as Result;
use central_link_protocol::ticket_authority_feed::{AuthorityDelta, AuthorityFloor};
use fleet_signin::ticket_authority::{AdmittedTicket, WorkspaceDenial};
use workspace_capability_ticket::{VerifiedWorkspaceCapabilityTicket, WorkspacePermissions};
use workspace_ids::{PersonId, WorkspaceId};

/// Every grant Central signed into the ticket carries `expected`: write as well as read exactly
/// where the person's role drives sessions (`mac-cutover/DEL-16`).
pub(super) fn expect_signed_permissions(
    verified: &VerifiedWorkspaceCapabilityTicket,
    expected: WorkspacePermissions,
    label: &str,
) -> Result<()> {
    let signed: Vec<WorkspacePermissions> = verified
        .grants()
        .iter()
        .map(|grant| grant.permissions)
        .collect();
    if signed.is_empty() || signed.iter().any(|permissions| *permissions != expected) {
        return Err(format!("{label}: Central signed {signed:?}, expected {expected:?}").into());
    }
    Ok(())
}

/// The ticket admitted exactly `granted` and denied exactly `denied`, in any order.
pub(super) fn expect_grants(
    admitted: &AdmittedTicket,
    granted: &[&WorkspaceId],
    denied: &[(&WorkspaceId, WorkspaceDenial)],
    label: &str,
) -> Result<()> {
    let actual: Vec<WorkspaceId> = admitted
        .principal
        .workspace_ticket()
        .map(|ticket| {
            ticket
                .grants()
                .iter()
                .map(|grant| grant.workspace_id.clone())
                .collect()
        })
        .unwrap_or_default();
    let expected_denied: Vec<(WorkspaceId, WorkspaceDenial)> = denied
        .iter()
        .map(|(workspace, denial)| ((*workspace).clone(), *denial))
        .collect();
    if sorted(actual.clone()) != sorted(granted.iter().map(|id| (*id).clone()).collect())
        || sorted_denials(admitted.denied.clone()) != sorted_denials(expected_denied)
    {
        return Err(format!(
            "{label}: admitted {actual:?} and denied {:?}, expected {granted:?} and {denied:?}",
            admitted.denied
        )
        .into());
    }
    Ok(())
}

pub(super) fn expect_membership(
    delta: AuthorityDelta,
    person: &PersonId,
    workspace: &WorkspaceId,
    epoch: u64,
    reads: bool,
    label: &str,
) -> Result<()> {
    let expected = AuthorityDelta::Floor {
        floor: AuthorityFloor::Membership {
            person_id: person.clone(),
            workspace_id: workspace.clone(),
            workspace_auth_epoch: epoch,
            reads_sessions: reads,
        },
    };
    expect_delta(delta, &expected, label)
}

pub(super) fn expect_allowance(
    delta: AuthorityDelta,
    workspace: &WorkspaceId,
    generation: u64,
    active: bool,
    label: &str,
) -> Result<()> {
    let expected = AuthorityDelta::Floor {
        floor: AuthorityFloor::Allowance {
            workspace_id: workspace.clone(),
            allowance_generation: generation,
            active,
        },
    };
    expect_delta(delta, &expected, label)
}

pub(super) fn expect_person(
    delta: AuthorityDelta,
    person: &PersonId,
    revision: i64,
    label: &str,
) -> Result<()> {
    let expected = AuthorityDelta::Floor {
        floor: AuthorityFloor::Person {
            person_id: person.clone(),
            revision,
            admits: true,
        },
    };
    expect_delta(delta, &expected, label)
}

pub(super) fn expect_key_revoked(delta: AuthorityDelta, kid: &str, label: &str) -> Result<()> {
    let expected = AuthorityDelta::TicketKeyRevoked { kid: kid.parse()? };
    expect_delta(delta, &expected, label)
}

fn expect_delta(delta: AuthorityDelta, expected: &AuthorityDelta, label: &str) -> Result<()> {
    if &delta != expected {
        return Err(format!("{label}: received {delta:?}, expected {expected:?}").into());
    }
    Ok(())
}

pub(super) fn sorted(mut workspaces: Vec<WorkspaceId>) -> Vec<WorkspaceId> {
    workspaces.sort();
    workspaces
}

pub(super) fn sorted_denials(
    mut denied: Vec<(WorkspaceId, WorkspaceDenial)>,
) -> Vec<(WorkspaceId, WorkspaceDenial)> {
    denied.sort_by(|left, right| left.0.cmp(&right.0));
    denied
}
