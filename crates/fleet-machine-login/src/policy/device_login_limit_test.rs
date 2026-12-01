//! The per-machine allowance limit on approvals: an approval that would take
//! a machine past it is not permitted; one that activates nothing still is.
use super::super::{
    AllowanceInputs, Decided, EnrollmentChange, EnrollmentFacts, StoredAllowanceState,
    policy_fixture::{
        CountingIds, NOW_MS, allowance, allowance_records, approval, empty_facts, machine, time,
        workspace,
    },
};
use super::decide_device_login;
use central_storage::StoreFailure;
use fleet_contracts::{DecideDeviceLogin, DeviceLoginDecision, DeviceLoginRefusal};

/// An existing machine already using `active` workspaces, whose pairs for
/// workspaces 50 to 52 are as given.
fn machine_using(active: usize, pairs: [Option<StoredAllowanceState>; 3]) -> EnrollmentFacts {
    let mut facts = empty_facts();
    facts.machine = Some(machine(2));
    facts.active_allowances = Some(active);
    facts.allowances = AllowanceInputs::Selected(
        (50..)
            .zip(pairs)
            .map(|(n, pair)| (workspace(n), pair.map(|state| allowance(n, state))))
            .collect(),
    );
    facts
}

fn approving(workspaces: &[u64]) -> DecideDeviceLogin {
    DecideDeviceLogin {
        allowed_workspaces: workspaces
            .iter()
            .map(|n| workspace(*n))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap(),
        ..approval()
    }
}

#[test]
fn an_approval_that_fills_the_machine_to_the_limit_carries_the_room_guard() {
    // Arrange: 510 active, and two workspaces with no pair.
    let facts = machine_using(510, [None, None, None]);

    // Act
    let plan = decide_device_login(
        &approving(&[50, 51]),
        &facts,
        NOW_MS,
        time(NOW_MS),
        &CountingIds::new(),
    )
    .unwrap();

    // Assert
    assert!(matches!(plan.answer, DeviceLoginDecision::Approved { .. }));
    assert_eq!(
        plan.changes[2],
        EnrollmentChange::GuardAllowanceRoom {
            machine_id: machine(2).machine_id,
            activations: 2,
        }
    );
    assert_eq!(allowance_records(&plan).count(), 2);
}

#[test]
fn an_approval_that_would_pass_the_limit_is_not_permitted_and_plans_nothing() {
    // Arrange: 510 active; one withdrawn pair and two absent ones make three.
    let facts = machine_using(510, [Some(StoredAllowanceState::Withdrawn), None, None]);
    let ids = CountingIds::new();

    // Act
    let plan = decide_device_login(
        &approving(&[50, 51, 52]),
        &facts,
        NOW_MS,
        time(NOW_MS),
        &ids,
    )
    .unwrap();

    // Assert
    assert_eq!(
        plan,
        Decided::unchanged(DeviceLoginDecision::Refused {
            reason: DeviceLoginRefusal::NotPermitted {}
        })
    );
    assert_eq!(ids.minted(), 0);
}

#[test]
fn an_approval_at_the_limit_that_activates_nothing_is_still_approved() {
    // Arrange: 512 active, two of them the approval's own workspaces.
    let active = Some(StoredAllowanceState::Active);
    let facts = machine_using(512, [active, active, None]);

    for workspaces in [&[50, 51][..], &[]] {
        // Act
        let plan = decide_device_login(
            &approving(workspaces),
            &facts,
            NOW_MS,
            time(NOW_MS),
            &CountingIds::new(),
        )
        .unwrap();

        // Assert: no activation, so no room guard and no allowance change.
        assert!(matches!(plan.answer, DeviceLoginDecision::Approved { .. }));
        assert!(plan.changes.iter().all(|change| !matches!(
            change,
            EnrollmentChange::GuardAllowanceRoom { .. } | EnrollmentChange::RecordAllowance { .. }
        )));
    }
}

#[test]
fn an_activating_approval_without_the_machines_count_is_refused_as_corrupt() {
    // Arrange
    let mut facts = machine_using(0, [None, None, None]);
    facts.active_allowances = None;

    // Act
    let decided = decide_device_login(
        &approving(&[50]),
        &facts,
        NOW_MS,
        time(NOW_MS),
        &CountingIds::new(),
    );

    // Assert
    assert!(matches!(decided, Err(StoreFailure::Corrupt { .. })));
}
