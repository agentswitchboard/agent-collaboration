use std::sync::Arc;

use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_log::SearchReadScope;
use switchboard_session_ports::{
    TicketAuthorityFloors,
    test_support::{fixture_feed_epoch, local_owner_reader, read_grant, workspace_ticket_reader},
};
use workspace_ids::{PersonId, WorkspaceId};

use super::{authorize_search, authorize_session};
use crate::revocation_gate::RevocationGate;

const FLOORS: TicketAuthorityFloors = TicketAuthorityFloors {
    organization_revision: 1,
    person_revision: 1,
};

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

/// A gate whose ticket authority feed has synced, in the session fixture tickets name.
fn ready_gate() -> RevocationGate {
    let clock: Arc<dyn RuntimeClock> = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let gate = RevocationGate::new(clock);
    gate.authority_ready(fixture_feed_epoch());
    gate
}

#[test]
fn a_workspace_session_needs_a_grant_for_that_workspace_even_on_loopback() {
    let (a, b) = (workspace("000a"), workspace("000b"));
    let gate = ready_gate();
    let remote =
        workspace_ticket_reader(person(), FLOORS, vec![read_grant(a.clone(), 1, 1)]).expect("mint");
    let owner = local_owner_reader(person()).expect("mint");

    assert!(authorize_session(&remote, Some(&a), &gate).is_some());
    assert!(authorize_session(&remote, Some(&b), &gate).is_none());
    assert!(
        authorize_session(&owner, Some(&a), &gate).is_none(),
        "loopback never bypasses a workspace's grant"
    );
}

#[test]
fn a_local_only_session_is_read_by_the_local_owner_alone() {
    let a = workspace("000a");
    let gate = ready_gate();
    let remote =
        workspace_ticket_reader(person(), FLOORS, vec![read_grant(a, 1, 1)]).expect("mint");
    let owner = local_owner_reader(person()).expect("mint");

    assert!(authorize_session(&remote, None, &gate).is_none());
    assert!(authorize_session(&owner, None, &gate).is_some());
}

#[test]
fn a_stale_grant_is_refused_at_admission_and_search_scopes_follow_reach() {
    let (a, b) = (workspace("000a"), workspace("000b"));
    let gate = ready_gate();
    let remote = workspace_ticket_reader(
        person(),
        FLOORS,
        vec![read_grant(b.clone(), 1, 1), read_grant(a.clone(), 1, 1)],
    )
    .expect("mint");
    let owner = local_owner_reader(person()).expect("mint");

    let search = authorize_search(&remote, &gate).expect("search");
    assert_eq!(
        search.scope,
        SearchReadScope::Workspaces(vec![a.clone(), b.clone()])
    );
    assert_eq!(
        authorize_search(&owner, &gate).expect("owner search").scope,
        SearchReadScope::LocalOnlyAndWorkspaces(Vec::new())
    );

    gate.advance_allowance_generation(&a, 2);
    assert!(authorize_session(&remote, Some(&a), &gate).is_none());
    assert!(authorize_session(&remote, Some(&b), &gate).is_some());
    assert!(
        authorize_search(&remote, &gate).is_none(),
        "a search over a revoked workspace is refused whole"
    );
}
