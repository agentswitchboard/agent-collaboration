//! `mac-cutover/DEL-15` (Lead decision G6): who may load a saved session. Load admission runs
//! the read service's one order: the local owner alone loads only sessions bound to no
//! workspace, a ticket loads only its granted workspaces' sessions, the owner with their own
//! ticket loads both; every refusal is the same bytes and unfenced, and an admitted load's
//! replies pass the barrier of the authority that admitted it.

use switchboard_session_calls::{
    AuthorizedSessionEnding, LoadResponse, SessionCallResponse, SessionReadEnding, StartAgainReason,
};
use switchboard_session_ports::authority_mint::{VerifiedReadProof, mint_verified_principal};
use switchboard_session_ports::test_support::read_grant;
use switchboard_session_ports::{ReleaseGuard, VerifiedReadPrincipal};
use switchboard_session_read_service::{LoadAdmission, ReadConnection};
use workspace_ids::SessionReadAddress;

use crate::support::{FLOORS, Rig, finished, owner, person, ticket_reader, workspace};

fn owner_with_ticket(workspaces: &[&workspace_ids::WorkspaceId]) -> VerifiedReadPrincipal {
    let ticket = ticket_reader(person(1), workspaces);
    let authority = ticket.workspace_ticket().expect("ticket");
    mint_verified_principal(
        person(1),
        VerifiedReadProof::LocalOwnerWithWorkspaceTicket {
            ticket: authority.fence(),
            grants: workspaces
                .iter()
                .map(|workspace| read_grant((*workspace).clone(), 1, 1))
                .collect(),
        },
    )
    .expect("mint")
}

async fn admits(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    address: &SessionReadAddress,
) -> bool {
    matches!(
        connection.admit_load(principal, address).await,
        LoadAdmission::Admitted(_)
    )
}

/// The refusal a refused load gets, and that it is handed over unfenced.
async fn unfenced_refusal(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    address: &SessionReadAddress,
) -> String {
    let LoadAdmission::Ended(guarded) = connection.admit_load(principal, address).await else {
        panic!("expected the load to end");
    };
    let (reply, guard) = guarded.into_parts();
    assert!(matches!(guard, ReleaseGuard::Unfenced));
    assert_eq!(
        reply,
        LoadResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    );
    serde_json::to_string(&reply).expect("json")
}

#[tokio::test]
async fn each_reader_loads_exactly_its_reach() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let local = rig.add_session("local-only", None, false).await;
    let in_a = rig.add_session("in-a", Some(&a), false).await;
    let in_b = rig.add_session("in-b", Some(&b), false).await;
    for session in [&local, &in_a, &in_b] {
        rig.save(session, finished("i1", 1, "saved")).await;
    }
    let connection = rig.connect();
    let ticket_a = ticket_reader(person(2), &[&a]);
    let owner_a = owner_with_ticket(&[&a]);
    let cases = [
        (&owner(), [true, false, false]),
        (&ticket_a, [false, true, false]),
        (&owner_a, [true, true, false]),
    ];
    for (principal, expected) in cases {
        let found = [
            admits(&connection, principal, &local.address).await,
            admits(&connection, principal, &in_a.address).await,
            admits(&connection, principal, &in_b.address).await,
        ];
        assert_eq!(found, expected, "{:?}", principal.reach());
    }
}

/// A session that does not exist and one the caller may not load are refused with the same
/// bytes, and neither refusal is fenced.
#[tokio::test]
async fn nonexistent_and_unauthorized_loads_are_the_same_unfenced_refusal() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let in_a = rig.add_session("in-a", Some(&a), false).await;
    rig.save(&in_a, finished("i1", 1, "saved")).await;
    let connection = rig.connect();
    let mut missing = in_a.address.clone();
    missing.session_id = "no-such-session".parse().expect("session id");
    let unauthorized = unfenced_refusal(&connection, &owner(), &in_a.address).await;
    let nonexistent =
        unfenced_refusal(&connection, &ticket_reader(person(2), &[&a]), &missing).await;
    assert_eq!(unauthorized, nonexistent);
}

/// An authorized caller naming an old attachment ends with an addressed start-again, fenced by
/// its authority: an advance before hand-over turns it into the one refusal.
#[tokio::test]
async fn an_authorized_ending_is_fenced_by_the_admitting_authority() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let in_a = rig.add_session("in-a", Some(&a), false).await;
    rig.save(&in_a, finished("i1", 1, "saved")).await;
    rig.directory.move_attachment(&in_a.address.session_id);
    let connection = rig.connect();
    let LoadAdmission::Ended(guarded) = connection
        .admit_load(&ticket_reader(person(2), &[&a]), &in_a.address)
        .await
    else {
        panic!("expected the load to end");
    };
    assert_eq!(
        guarded.reply(),
        &SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::StartAgain {
                    address: in_a.address.clone(),
                    reason: StartAgainReason::AttachmentChanged,
                },
            },
        }
    );
    let (_, guard) = guarded.into_parts();
    let ReleaseGuard::Fenced { barrier, refusal } = guard else {
        panic!("an authorized ending is fenced");
    };
    rig.gate
        .advance_person_revision(&person(2), FLOORS.person_revision + 1);
    assert!(barrier.hand_over(Box::new(|| {})).await.is_err());
    assert_eq!(
        refusal,
        LoadResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    );
}

/// An admitted load's barrier holds until its workspace's authority advances.
#[tokio::test]
async fn an_admitted_loads_barrier_follows_its_workspace() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let in_a = rig.add_session("in-a", Some(&a), false).await;
    rig.save(&in_a, finished("i1", 1, "saved")).await;
    let connection = rig.connect();
    let LoadAdmission::Admitted(admitted) = connection
        .admit_load(&ticket_reader(person(2), &[&a]), &in_a.address)
        .await
    else {
        panic!("expected an admitted load");
    };
    assert_eq!(admitted.entry.log_key, in_a.key);
    assert!(!admitted.entry.running);
    assert!(admitted.barrier.hand_over(Box::new(|| {})).await.is_ok());
    rig.gate.advance_allowance_generation(&a, 2);
    assert!(admitted.barrier.hand_over(Box::new(|| {})).await.is_err());
}
