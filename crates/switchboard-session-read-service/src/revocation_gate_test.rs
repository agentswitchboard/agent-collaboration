use router_clock::ClockNow as _;
use std::sync::Arc;
use std::time::Duration;

use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_ports::{
    AdmittedTicketBinding, TicketAuthorityFloors, TicketFence, WorkspaceFence,
};
use workspace_ids::{PersonId, TicketAuthoritySyncId, TicketSigningKeyId, WorkspaceId};

use super::{ReleaseFence, RevocationGate};

/// 2027-01-15T08:00:00Z, the clock every test starts at.
const START_MS: u64 = 1_800_000_000_000;
/// The ticket every fenced read here was admitted under expires five minutes after the start.
const EXPIRES_AT_MS: u64 = START_MS + 300_000;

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

fn kid() -> TicketSigningKeyId {
    "01a22cbe-5137-73dd-920f-768512de00c1".parse().expect("kid")
}

fn epoch(last: &str) -> TicketAuthoritySyncId {
    format!("01a22cbe-5137-73dd-920f-768512de0e{last}")
        .parse()
        .expect("epoch")
}

fn fence(workspaces: &[&WorkspaceId]) -> ReleaseFence {
    ReleaseFence {
        session: None,
        person_id: person(),
        ticket: Some(TicketFence {
            floors: TicketAuthorityFloors {
                organization_revision: 5,
                person_revision: 7,
            },
            binding: AdmittedTicketBinding {
                kid: kid(),
                expires_at_ms: EXPIRES_AT_MS,
                feed_epoch: epoch("01"),
            },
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

fn local_owner_fence() -> ReleaseFence {
    ReleaseFence {
        session: None,
        person_id: person(),
        ticket: None,
        workspaces: Vec::new(),
    }
}

fn clock() -> Arc<ManualClock> {
    let start = chrono::DateTime::from_timestamp_millis(i64::try_from(START_MS).expect("ms"))
        .expect("start");
    Arc::new(ManualClock::new(start))
}

fn gate_on(clock: &Arc<ManualClock>) -> RevocationGate {
    RevocationGate::new(Arc::clone(clock) as Arc<dyn RuntimeClock>)
}

/// A gate whose ticket authority feed session `01` has synced.
fn ready_gate() -> RevocationGate {
    let gate = gate_on(&clock());
    gate.authority_ready(epoch("01"));
    gate
}

#[test]
fn a_workspace_advance_cuts_that_workspace_and_leaves_the_other() {
    let (a, b) = (workspace("000a"), workspace("000b"));
    let gate = ready_gate();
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
    let gate = ready_gate();
    gate.advance_person_revision(&person(), 8);
    assert!(!gate.holds(&fence(&[&a])));
    assert!(!gate.holds(&fence(&[&b])));

    let organization = ready_gate();
    organization.advance_organization_revision(6);
    assert!(!organization.holds(&fence(&[&a])));
    assert!(!organization.holds(&fence(&[&b])));
}

#[test]
fn values_only_move_forward_and_a_local_read_without_a_ticket_is_not_fenced() {
    let a = workspace("000a");
    let gate = ready_gate();
    gate.advance_workspace_auth_epoch(&person(), &a, 9);
    gate.advance_workspace_auth_epoch(&person(), &a, 1);
    assert!(
        !gate.holds(&fence(&[&a])),
        "an older value never undoes a newer one"
    );

    gate.advance_person_revision(&person(), 100);
    gate.advance_organization_revision(100);
    assert!(gate.holds(&local_owner_fence()));
}

/// Until the feed syncs, and from the moment its link is lost, every read under a ticket or a
/// workspace is cut; the local owner's own read is not. Values survive the loss and only move
/// forward when the feed is ready again.
#[test]
fn reads_under_a_ticket_fail_closed_while_the_feed_is_unavailable() {
    let a = workspace("000a");
    let gate = gate_on(&clock());
    assert!(!gate.holds(&fence(&[&a])), "no feed has synced");
    assert!(
        !gate.holds(&ReleaseFence {
            ticket: None,
            ..fence(&[&a])
        }),
        "a workspace read is fenced even without a ticket"
    );
    assert!(gate.holds(&local_owner_fence()));

    gate.authority_ready(epoch("01"));
    assert!(gate.holds(&fence(&[&a])));

    let advances = gate.advances();
    gate.authority_lost();
    assert!(
        advances.has_changed().expect("gate alive"),
        "a waiting follow re-checks its fence on the loss"
    );
    assert!(!gate.holds(&fence(&[&a])));
    assert!(gate.holds(&local_owner_fence()));

    gate.advance_workspace_auth_epoch(&person(), &a, 4);
    gate.authority_ready(epoch("01"));
    assert!(
        !gate.holds(&fence(&[&a])),
        "a value applied while unavailable still cuts once ready"
    );
}

/// F2: with every floor unchanged, a read under a ticket is cut when the key that signed it is
/// removed, when the injected clock reaches its expiry, and when a different feed session is
/// the ready one. A read under no ticket is untouched by all three.
///
/// Wrong-build falsifier: a gate that compared only floors releases all three.
#[test]
fn a_removed_key_an_expiry_and_a_replaced_feed_session_each_cut_a_ticket_read() {
    let a = workspace("000a");

    let removed = ready_gate();
    let advances = removed.advances();
    removed.ticket_key_removed(&kid());
    assert!(advances.has_changed().expect("gate alive"));
    assert!(!removed.holds(&fence(&[&a])), "the signing key was removed");
    assert!(removed.holds(&local_owner_fence()));

    let time = clock();
    let expiring = gate_on(&time);
    expiring.authority_ready(epoch("01"));
    time.advance(Duration::from_millis(EXPIRES_AT_MS - START_MS - 1))
        .expect("advance");
    assert!(
        expiring.holds(&fence(&[&a])),
        "one millisecond before expiry"
    );
    time.advance(Duration::from_millis(1)).expect("advance");
    assert!(
        !expiring.holds(&fence(&[&a])),
        "expired on the injected clock"
    );
    assert!(expiring.holds(&local_owner_fence()));

    let replaced = ready_gate();
    replaced.authority_ready(epoch("02"));
    assert!(
        !replaced.holds(&fence(&[&a])),
        "admitted under the replaced session, equal floors notwithstanding"
    );
    let mut readmitted = fence(&[&a]);
    if let Some(ticket) = readmitted.ticket.as_mut() {
        ticket.binding.feed_epoch = epoch("02");
    }
    assert!(
        replaced.holds(&readmitted),
        "re-admitted under the new session"
    );
}

/// The expiry wake is computed on the injected clock's elapsed time from its UTC reading.
#[test]
fn the_expiry_deadline_is_the_remaining_ticket_life_on_the_injected_clock() {
    let time = clock();
    let gate = gate_on(&time);
    time.advance(Duration::from_millis(100_000))
        .expect("advance");
    let now = time.monotonic_now();
    assert_eq!(
        gate.ticket_expiry_deadline(&fence(&[])),
        Some(now.after(Duration::from_millis(200_000)))
    );
    assert_eq!(gate.ticket_expiry_deadline(&local_owner_fence()), None);
}

#[tokio::test]
async fn release_checks_at_hand_over_not_at_preparation() {
    let a = workspace("000a");
    let gate = ready_gate();
    let admitted = fence(&[&a]);
    assert!(gate.holds(&admitted), "admitted");
    gate.advance_workspace_auth_epoch(&person(), &a, 4);

    assert_eq!(
        gate.release(&admitted, "prepared reply").await,
        Err(super::Revoked)
    );
}

#[tokio::test]
async fn a_loss_between_preparation_and_hand_over_refuses_the_reply() {
    let a = workspace("000a");
    let gate = ready_gate();
    let admitted = fence(&[&a]);
    assert!(gate.holds(&admitted), "admitted");
    gate.authority_lost();

    assert_eq!(
        gate.release(&admitted, "prepared reply").await,
        Err(super::Revoked)
    );
}
