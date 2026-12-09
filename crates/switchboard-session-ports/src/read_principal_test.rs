use std::collections::BTreeSet;

use super::{
    AdmittedTicketBinding, AuthorizedWorkspaceGrant, ReadReach, RevocationFenceSnapshot,
    TicketAuthorityFloors, TicketFence, WorkspaceFence, WorkspaceSessionPermission,
};
use crate::authority_mint::{PrincipalMintError, VerifiedReadProof, mint_verified_principal};
use workspace_ids::{PersonId, WorkspaceId};

const PERSON: &str = "01890f2e-7b4c-7cc0-98c4-000000000010";
const WORKSPACE_A: &str = "01890f2e-7b4c-7cc0-98c4-0000000000a1";
const WORKSPACE_B: &str = "01890f2e-7b4c-7cc0-98c4-0000000000b2";
const KID: &str = "01890f2e-7b4c-7cc0-98c4-0000000000c3";
const FEED_EPOCH: &str = "01890f2e-7b4c-7cc0-98c4-0000000000d4";

const FLOORS: TicketAuthorityFloors = TicketAuthorityFloors {
    organization_revision: 4,
    person_revision: 9,
};

fn ticket() -> TicketFence {
    TicketFence {
        floors: FLOORS,
        binding: AdmittedTicketBinding {
            kid: KID.parse().unwrap(),
            expires_at_ms: 1_800_000_300_000,
            feed_epoch: FEED_EPOCH.parse().unwrap(),
        },
    }
}

fn person() -> PersonId {
    PERSON.parse().unwrap()
}

fn workspace(text: &str) -> WorkspaceId {
    text.parse().unwrap()
}

fn grant(workspace_id: &str, epoch: u64, allowance: u64) -> AuthorizedWorkspaceGrant {
    AuthorizedWorkspaceGrant {
        workspace_id: workspace(workspace_id),
        permissions: BTreeSet::from([WorkspaceSessionPermission::ReadSessions]),
        workspace_auth_epoch: epoch,
        allowance_generation: allowance,
    }
}

/// The fence carries the admitting key, expiry and feed session as well as the floors, so a
/// release can refuse a removed key, an expired ticket or a replaced feed session.
#[test]
fn a_workspace_ticket_principal_captures_every_fence_it_was_admitted_under() {
    let principal = mint_verified_principal(
        person(),
        VerifiedReadProof::WorkspaceTicket {
            ticket: ticket(),
            grants: vec![grant(WORKSPACE_A, 3, 1), grant(WORKSPACE_B, 7, 2)],
        },
    )
    .unwrap();

    assert!(!principal.is_local_owner());
    assert_eq!(principal.person_id(), &person());
    assert_eq!(
        principal.revocation_fence(),
        RevocationFenceSnapshot {
            person_id: person(),
            ticket: Some(ticket()),
            workspaces: vec![
                WorkspaceFence {
                    workspace_id: workspace(WORKSPACE_A),
                    workspace_auth_epoch: 3,
                    allowance_generation: 1,
                },
                WorkspaceFence {
                    workspace_id: workspace(WORKSPACE_B),
                    workspace_auth_epoch: 7,
                    allowance_generation: 2,
                },
            ],
        }
    );
}

#[test]
fn a_local_owner_without_a_ticket_reaches_no_workspace() {
    let principal = mint_verified_principal(person(), VerifiedReadProof::LocalOwner).unwrap();
    assert!(principal.is_local_owner());
    assert_eq!(principal.reach(), &ReadReach::LocalOwner);
    assert_eq!(principal.workspace_ticket(), None);
    let fence = principal.revocation_fence();
    assert_eq!(fence.ticket, None);
    assert!(fence.workspaces.is_empty());
}

#[test]
fn a_local_owner_with_a_ticket_keeps_both_reaches() {
    let principal = mint_verified_principal(
        person(),
        VerifiedReadProof::LocalOwnerWithWorkspaceTicket {
            ticket: ticket(),
            grants: vec![grant(WORKSPACE_A, 1, 1)],
        },
    )
    .unwrap();
    assert!(principal.is_local_owner());
    let held = principal.workspace_ticket().unwrap();
    assert_eq!(held.floors(), FLOORS);
    assert_eq!(held.fence(), ticket());
    assert_eq!(held.grants(), [grant(WORKSPACE_A, 1, 1)]);
}

#[test]
fn the_mint_refuses_tickets_that_could_not_have_been_issued() {
    let mut no_permission = grant(WORKSPACE_B, 1, 1);
    no_permission.permissions.clear();
    for (grants, expected) in [
        (vec![], PrincipalMintError::NoWorkspaceGrant),
        (
            vec![grant(WORKSPACE_A, 1, 1), grant(WORKSPACE_A, 2, 2)],
            PrincipalMintError::DuplicateWorkspaceGrant(workspace(WORKSPACE_A)),
        ),
        (
            vec![no_permission],
            PrincipalMintError::EmptyPermissions(workspace(WORKSPACE_B)),
        ),
    ] {
        for proof in [
            VerifiedReadProof::WorkspaceTicket {
                ticket: ticket(),
                grants: grants.clone(),
            },
            VerifiedReadProof::LocalOwnerWithWorkspaceTicket {
                ticket: ticket(),
                grants: grants.clone(),
            },
        ] {
            assert_eq!(
                mint_verified_principal(person(), proof),
                Err(expected.clone())
            );
        }
    }
}
