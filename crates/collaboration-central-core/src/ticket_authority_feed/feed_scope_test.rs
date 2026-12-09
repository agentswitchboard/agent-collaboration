use super::{ScopeStep, ScopeTracker, TicketAuthorityScope};
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::ticket_authority_feed::{AuthorityDelta, AuthorityFloor};
use fleet_signin::revocation_log::{
    AllowanceAuthorityChange, AllowanceAuthorityState, CentralRevocationEvent,
    MembershipAuthorityChange, PersonFloorAuthorityState, PersonFloorChange,
};
use hegel::generators as gs;
use std::collections::BTreeSet;
use workspace_ids::{MachineId, PersonId, WorkspaceId};
use workspace_model::workspace_membership::{MembershipState, WorkspaceRole};

const PEOPLE: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000c001",
    "019f0000-0000-7000-8000-00000000c002",
];
const MACHINES: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000c101",
    "019f0000-0000-7000-8000-00000000c102",
];
const WORKSPACES: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000c201",
    "019f0000-0000-7000-8000-00000000c202",
];

fn person(index: usize) -> PersonId {
    PEOPLE[index].parse().unwrap()
}

fn machine(index: usize) -> MachineId {
    MACHINES[index].parse().unwrap()
}

fn workspace(index: usize) -> WorkspaceId {
    WORKSPACES[index].parse().unwrap()
}

fn membership(p: usize, w: usize, epoch: u64) -> CentralRevocationEvent {
    CentralRevocationEvent::MembershipChanged(MembershipAuthorityChange {
        workspace_id: workspace(w),
        person_id: person(p),
        workspace_auth_epoch: epoch,
        state: MembershipState::Active,
        role: WorkspaceRole::WorkspaceOperator,
    })
}

fn allowance(m: usize, w: usize, generation: u64) -> CentralRevocationEvent {
    CentralRevocationEvent::AllowanceChanged(AllowanceAuthorityChange {
        machine_id: machine(m),
        workspace_id: workspace(w),
        allowance_generation: generation,
        state: AllowanceAuthorityState::Withdrawn,
    })
}

fn person_floor(p: usize, revision: i64) -> CentralRevocationEvent {
    CentralRevocationEvent::PersonFloorChanged(PersonFloorChange {
        person_id: person(p),
        minimum_revision: revision,
        state: PersonFloorAuthorityState::Active,
    })
}

#[test]
fn a_withdrawal_on_another_machine_never_reaches_this_machines_feed() {
    let mut tracker = ScopeTracker::new(TicketAuthorityScope::Machine {
        machine: machine(0),
    });
    tracker.hold_workspace(workspace(0));
    assert!(tracker.project(&allowance(1, 0, 2)).is_empty());
    assert!(matches!(
        tracker.project(&allowance(0, 0, 2)).as_slice(),
        [ScopeStep::Push(AuthorityDelta::Floor {
            floor: AuthorityFloor::Allowance { active: false, .. }
        })]
    ));
}

#[test]
fn a_workspace_newly_allowed_on_the_machine_asks_for_its_members() {
    let mut tracker = ScopeTracker::new(TicketAuthorityScope::Machine {
        machine: machine(0),
    });
    let steps = tracker.project(&allowance(0, 1, 1));
    assert_eq!(
        steps.last(),
        Some(&ScopeStep::ExpandWorkspace(workspace(1)))
    );
    let steps = tracker.project(&membership(1, 1, 1));
    assert_eq!(steps.first(), Some(&ScopeStep::ExpandPerson(person(1))));
}

/// Scope isolation (plan §2): a daemon feed for person 0 on machine 0, and the Router feed of
/// machine 0, each receive exactly the changes in their scope. Another person's floors and
/// memberships never reach the daemon; another machine's allowances never reach either; and a
/// change outside the scope projects to nothing, so it never takes a `stream_seq`.
///
/// Wrong-build falsifier: a projection that matched allowances on the workspace alone would push
/// machine 1's withdrawal into machine 0's feeds.
#[test]
fn hegel_each_feed_receives_exactly_its_scope() {
    let mut reach = ReachTracker::new(&[
        "daemon_pushed",
        "daemon_skipped_other_person",
        "router_pushed",
        "router_skipped_other_machine",
        "expansion",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let mut daemon = ScopeTracker::new(TicketAuthorityScope::PersonOnMachine {
            person: person(0),
            machine: machine(0),
        });
        let mut router = ScopeTracker::new(TicketAuthorityScope::Machine {
            machine: machine(0),
        });
        // The model: what each scope has been told about.
        let mut daemon_workspaces = BTreeSet::new();
        let mut router_workspaces = BTreeSet::new();
        let mut router_persons = BTreeSet::new();
        for step in 1..=case.draw(gs::integers::<u64>().min_value(1).max_value(25)) {
            let p = usize::from(case.draw(gs::booleans()));
            let m = usize::from(case.draw(gs::booleans()));
            let w = usize::from(case.draw(gs::booleans()));
            let kind = case.draw(gs::integers::<u8>().max_value(2));
            let (event, daemon_expected, router_expected) = match kind {
                0 => {
                    let daemon_in = p == 0;
                    let router_in = router_workspaces.contains(&w);
                    if daemon_in {
                        daemon_workspaces.insert(w);
                    }
                    if router_in {
                        router_persons.insert(p);
                    }
                    (membership(p, w, step), daemon_in, router_in)
                }
                1 => {
                    let daemon_in = m == 0 && daemon_workspaces.contains(&w);
                    let router_in = m == 0;
                    if router_in {
                        router_workspaces.insert(w);
                    }
                    (allowance(m, w, step), daemon_in, router_in)
                }
                _ => {
                    let daemon_in = p == 0;
                    let router_in = router_persons.contains(&p);
                    (
                        person_floor(p, i64::try_from(step).unwrap()),
                        daemon_in,
                        router_in,
                    )
                }
            };
            let daemon_steps = daemon.project(&event);
            let router_steps = router.project(&event);
            assert_eq!(
                !daemon_steps.is_empty(),
                daemon_expected,
                "daemon {event:?}"
            );
            assert_eq!(
                !router_steps.is_empty(),
                router_expected,
                "router {event:?}"
            );
            for step in daemon_steps.iter().chain(&router_steps) {
                if matches!(
                    step,
                    ScopeStep::ExpandWorkspace(_) | ScopeStep::ExpandPerson(_)
                ) {
                    reach.mark("expansion");
                }
            }
            for step in &daemon_steps {
                if let ScopeStep::Push(AuthorityDelta::Floor { floor }) = step {
                    match floor {
                        AuthorityFloor::Person { person_id, .. }
                        | AuthorityFloor::Membership { person_id, .. } => {
                            assert_eq!(person_id, &person(0), "another person's floor leaked");
                        }
                        AuthorityFloor::Organization { .. } | AuthorityFloor::Allowance { .. } => {}
                    }
                }
            }
            if daemon_expected {
                reach.mark("daemon_pushed");
            } else if kind != 1 && p == 1 {
                reach.mark("daemon_skipped_other_person");
            }
            if router_expected {
                reach.mark("router_pushed");
            } else if kind == 1 && m == 1 {
                reach.mark("router_skipped_other_machine");
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
}
