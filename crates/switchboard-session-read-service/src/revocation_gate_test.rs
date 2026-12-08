use switchboard_session_ports::{TicketAuthorityFloors, WorkspaceFence};
use workspace_ids::{PersonId, WorkspaceId};

use super::{ReleaseFence, RevocationGate};

fn person() -> PersonId {
    "01a22cbe-5137-73dd-920f-768512de0001"
        .parse()
        .expect("person")
}

fn workspace(last: &str) -> WorkspaceId {
    format!("01a22cbe-5137-73dd-920f-768512de{last}")
        .parse()
        .expect("workspace")
}

fn fence(workspaces: &[&WorkspaceId]) -> ReleaseFence {
    ReleaseFence {
        person_id: person(),
        ticket_floors: Some(TicketAuthorityFloors {
            organization_revision: 5,
            person_revision: 7,
        }),
        workspaces: workspaces
            .iter()
            .map(|workspace_id| WorkspaceFence {
                workspace_id: (*workspace_id).clone(),
                workspace_auth_epoch: 3,
                allowance_generation: 2,
            })
            .collect(),
    }
}

#[test]
fn a_workspace_advance_cuts_that_workspace_and_leaves_the_other() {
    let (a, b) = (workspace("000a"), workspace("000b"));
    let gate = RevocationGate::default();
    gate.advance_workspace_auth_epoch(&person(), &a, 3);
    assert!(gate.holds(&fence(&[&a])), "an equal epoch still holds");

    gate.advance_workspace_auth_epoch(&person(), &a, 4);
    assert!(!gate.holds(&fence(&[&a])));
    assert!(gate.holds(&fence(&[&b])));
    assert!(
        !gate.holds(&fence(&[&a, &b])),
        "a read that queried both workspaces is cut by either"
    );

    gate.advance_allowance_generation(&b, 3);
    assert!(!gate.holds(&fence(&[&b])));
}

#[test]
fn a_ticket_revision_advance_cuts_every_workspace_on_the_ticket() {
    let (a, b) = (workspace("000a"), workspace("000b"));
    let gate = RevocationGate::default();
    gate.advance_person_revision(&person(), 8);
    assert!(!gate.holds(&fence(&[&a])));
    assert!(!gate.holds(&fence(&[&b])));

    let organization = RevocationGate::default();
    organization.advance_organization_revision(6);
    assert!(!organization.holds(&fence(&[&a])));
    assert!(!organization.holds(&fence(&[&b])));
}

#[test]
fn values_only_move_forward_and_a_local_read_without_a_ticket_is_not_fenced() {
    let a = workspace("000a");
    let gate = RevocationGate::default();
    gate.advance_workspace_auth_epoch(&person(), &a, 9);
    gate.advance_workspace_auth_epoch(&person(), &a, 1);
    assert!(
        !gate.holds(&fence(&[&a])),
        "an older value never undoes a newer one"
    );

    gate.advance_person_revision(&person(), 100);
    gate.advance_organization_revision(100);
    assert!(gate.holds(&ReleaseFence {
        person_id: person(),
        ticket_floors: None,
        workspaces: Vec::new(),
    }));
}

#[tokio::test]
async fn release_checks_at_hand_over_not_at_preparation() {
    let a = workspace("000a");
    let gate = RevocationGate::default();
    let admitted = fence(&[&a]);
    assert!(gate.holds(&admitted), "admitted");
    gate.advance_workspace_auth_epoch(&person(), &a, 4);

    assert_eq!(
        gate.release(&admitted, "prepared reply").await,
        Err(super::Revoked)
    );
}
