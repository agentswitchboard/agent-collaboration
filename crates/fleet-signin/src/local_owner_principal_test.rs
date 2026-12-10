//! The principals a verified local owner proof grants, alone and with a ticket.

use super::*;
use crate::local_owner_proof::LocalOwnerProofAuthority;
use switchboard_session_ports::test_support::{read_grant, workspace_ticket_reader};
use switchboard_session_ports::{ReadReach, TicketAuthorityFloors};
use workspace_ids::{MachineId, PersonId, WorkspaceId};

const OWNER: &str = "019f0000-0000-7000-8000-000000000004";
const SOMEONE_ELSE: &str = "019f0000-0000-7000-8000-000000000044";
const NOW_MS: u64 = 1_800_000_000_000;

fn verified_owner_proof() -> VerifiedLocalOwnerProof {
    let machine: MachineId = "019f0000-0000-7000-8000-000000000005".parse().unwrap();
    let authority = LocalOwnerProofAuthority::new(501).unwrap();
    let owner: PersonId = OWNER.parse().unwrap();
    let token = authority.issuer().issue(&machine, &owner, NOW_MS).unwrap();
    authority
        .verifier()
        .verify(&token, &machine, NOW_MS)
        .unwrap()
}

fn admitted_ticket_of(person: &str) -> AdmittedTicket {
    let workspace: WorkspaceId = "019f0000-0000-7000-8000-000000001001".parse().unwrap();
    AdmittedTicket {
        principal: workspace_ticket_reader(
            person.parse().unwrap(),
            TicketAuthorityFloors {
                organization_revision: 1,
                person_revision: 1,
            },
            vec![read_grant(workspace, 3, 4)],
        )
        .unwrap(),
        denied: Vec::new(),
    }
}

#[test]
fn a_proof_alone_is_the_local_owner_reading_only_unbound_sessions() {
    let principal = verified_owner_proof().local_owner_principal().unwrap();
    assert_eq!(principal.person_id().as_str(), OWNER);
    assert_eq!(principal.reach(), &ReadReach::LocalOwner);
    assert!(principal.workspace_ticket().is_none());
}

#[test]
fn the_owners_own_ticket_adds_its_workspaces_to_the_local_owner() {
    let ticket = admitted_ticket_of(OWNER);
    let principal = verified_owner_proof()
        .local_owner_with_ticket_principal(&ticket)
        .unwrap();
    assert!(principal.is_local_owner());
    let ReadReach::LocalOwnerWithWorkspaceTicket(authority) = principal.reach() else {
        panic!("expected the combined reach, got {:?}", principal.reach());
    };
    let admitted = ticket.principal.workspace_ticket().unwrap();
    assert_eq!(authority.fence(), admitted.fence());
    assert_eq!(authority.grants(), admitted.grants());
}

#[test]
fn another_persons_ticket_never_rides_on_the_owners_proof() {
    assert_eq!(
        verified_owner_proof().local_owner_with_ticket_principal(&admitted_ticket_of(SOMEONE_ELSE)),
        Err(LocalOwnerPrincipalRefusal::TicketPersonIsNotTheOwner)
    );
}
