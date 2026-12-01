use super::*;
use crate::policy::policy_fixture::{
    ALLOWANCE_UPDATED_AT_MS, CountingIds, NOW_MS, NOW_S, allowance, enrolled, facts, machine,
    machine_id, person, time, workspace,
};
use crate::policy::{AllowanceEffect, StoredAllowanceState};
use fleet_signin::organization_change::{
    ChangeRequestId, MachineAllowanceChange, OrganizationChangeKind, OrganizationChangeRecord,
};

const OPERATION: &str = "personLink:018f1111-2222-7000-8000-000000000077";

pub(super) fn enrolled_facts(pair: Option<StoredAllowanceState>) -> EnrollmentFacts {
    enrolled_facts_on(50, pair)
}

fn enrolled_facts_on(workspace_n: u64, pair: Option<StoredAllowanceState>) -> EnrollmentFacts {
    let current = enrolled(60, 2, NOW_S);
    let mut facts = facts(current.clone(), Some(current), 3);
    facts.allowances = AllowanceInputs::Selected(
        [(
            workspace(workspace_n),
            pair.map(|state| allowance(workspace_n, state)),
        )]
        .into(),
    );
    facts
}

fn decide(
    enrollment: &EnrollmentFacts,
    workspace_state: Option<WorkspaceState>,
    recorded: &[StoredOrganizationChange],
    state: MachineAllowanceState,
) -> Decided<WorkspaceAllowanceAnswer> {
    decide_on(50, enrollment, workspace_state, recorded, state)
}

fn decide_on(
    workspace_n: u64,
    enrollment: &EnrollmentFacts,
    workspace_state: Option<WorkspaceState>,
    recorded: &[StoredOrganizationChange],
    state: MachineAllowanceState,
) -> Decided<WorkspaceAllowanceAnswer> {
    decide_counted(workspace_n, enrollment, workspace_state, recorded, state, 1)
}

/// Decides with the machine already using `active_allowances` workspaces.
pub(super) fn decide_counted(
    workspace_n: u64,
    enrollment: &EnrollmentFacts,
    workspace_state: Option<WorkspaceState>,
    recorded: &[StoredOrganizationChange],
    state: MachineAllowanceState,
    active_allowances: usize,
) -> Decided<WorkspaceAllowanceAnswer> {
    let workspace_id = workspace(workspace_n);
    let request = WorkspaceAllowanceRequest {
        operation: OPERATION,
        person: &person(),
        machine_id: &machine_id(),
        workspace_id: &workspace_id,
        state,
    };
    let facts = WorkspaceAllowanceFacts {
        enrollment,
        workspace: workspace_state,
        recorded,
        active_allowances,
    };
    decide_workspace_allowance(&request, &facts, time(NOW_MS), &CountingIds::new()).unwrap()
}

fn conflict() -> Decided<WorkspaceAllowanceAnswer> {
    Decided::unchanged(WorkspaceAllowanceAnswer::Refused(
        WorkspaceAllowanceRefusal::Conflict,
    ))
}

fn person_origin(state: MachineAllowanceState) -> OrganizationChangeOrigin {
    OrganizationChangeOrigin::Person {
        person_id: person().as_str().to_owned(),
        permission_checked: workspace_allowance_permission(state).to_owned(),
    }
}

/// The one allowance change, after the limit guard every activation carries.
pub(super) fn single_change(
    decided: &Decided<WorkspaceAllowanceAnswer>,
) -> (&MachineAllowanceChange, AllowanceEffect) {
    let (record, effect) = match decided.changes.as_slice() {
        [
            EnrollmentChange::GuardActiveAllowanceLimit {
                machine_id: guarded,
                limit,
            },
            EnrollmentChange::RecordAllowance { record, effect },
        ] => {
            assert_eq!(guarded, &machine_id());
            assert_eq!(*limit, MAX_ACTIVE_ALLOWANCES_PER_MACHINE);
            assert!(matches!(
                effect,
                AllowanceEffect::Insert | AllowanceEffect::Reactivate(_)
            ));
            (record, effect)
        }
        [EnrollmentChange::RecordAllowance { record, effect }] => {
            assert!(
                matches!(effect, AllowanceEffect::Withdraw(_)),
                "an activation must carry the limit guard"
            );
            (record, effect)
        }
        changes => panic!("expected one allowance change, got {changes:?}"),
    };
    (record, *effect)
}

#[test]
fn changing_a_pair_writes_one_person_audited_change_at_the_applying_time() {
    // Arrange
    let cases = [
        (None, MachineAllowanceState::Active, AllowanceEffect::Insert),
        (
            Some(StoredAllowanceState::Withdrawn),
            MachineAllowanceState::Active,
            AllowanceEffect::Reactivate(allowance(50, StoredAllowanceState::Withdrawn).id),
        ),
        (
            Some(StoredAllowanceState::Active),
            MachineAllowanceState::Withdrawn,
            AllowanceEffect::Withdraw(allowance(50, StoredAllowanceState::Active).id),
        ),
    ];

    for (observed, state, expected_effect) in cases {
        // Act
        let decided = decide(
            &enrolled_facts(observed),
            Some(WorkspaceState::Active),
            &[],
            state,
        );

        // Assert
        assert_eq!(
            decided.answer,
            WorkspaceAllowanceAnswer::Applied {
                state,
                updated_at_ms: NOW_MS
            }
        );
        assert_eq!(decided.written_at_ms, Some(NOW_MS));
        let (record, effect) = single_change(&decided);
        assert_eq!(effect, expected_effect);
        assert_eq!(record.state, state);
        assert_eq!(record.machine_id, machine_id());
        assert_eq!(record.workspace_id.as_str(), workspace(50).as_str());
        assert_eq!(record.origin, person_origin(state));
        assert_eq!(record.created_at_millis.0, NOW_MS);
        // The key names only the operation, never the workspace.
        assert_eq!(
            record.request_id,
            ChangeRequestId::try_from(format!("{OPERATION}:machineAllowanceChanged")).unwrap()
        );
    }
}

pub(super) fn unchanged_receipt(
    decided: &Decided<WorkspaceAllowanceAnswer>,
) -> &MachineAllowanceChange {
    let [EnrollmentChange::RecordUnchangedAllowance(record)] = decided.changes.as_slice() else {
        panic!(
            "expected one unchanged-pair receipt, got {:?}",
            decided.changes
        );
    };
    record
}

const UNCHANGED_PAIRS: [(Option<StoredAllowanceState>, MachineAllowanceState); 3] = [
    (
        Some(StoredAllowanceState::Active),
        MachineAllowanceState::Active,
    ),
    (
        Some(StoredAllowanceState::Withdrawn),
        MachineAllowanceState::Withdrawn,
    ),
    // Withdrawing a pair that was never allowed.
    (None, MachineAllowanceState::Withdrawn),
];

#[test]
fn a_pair_already_in_the_requested_state_records_only_the_operations_receipt() {
    for (observed, state) in UNCHANGED_PAIRS {
        // Act
        let decided = decide(
            &enrolled_facts(observed),
            Some(WorkspaceState::Active),
            &[],
            state,
        );

        // Assert: the answer is the confirming time, not the pair's older
        // stored time, so a replay of the receipt answers the same value.
        assert_ne!(ALLOWANCE_UPDATED_AT_MS, NOW_MS);
        assert_eq!(
            decided.answer,
            WorkspaceAllowanceAnswer::Applied {
                state,
                updated_at_ms: NOW_MS
            }
        );
        assert_eq!(decided.written_at_ms, Some(NOW_MS));
        let record = unchanged_receipt(&decided);
        assert_eq!(record.state, state);
        assert_eq!(record.machine_id, machine_id());
        assert_eq!(record.workspace_id.as_str(), workspace(50).as_str());
        assert_eq!(record.origin, person_origin(state));
        assert_eq!(record.created_at_millis.0, NOW_MS);
        // A receipt is keyed apart from a change, so the audit feed can leave it out.
        assert_eq!(
            record.request_id,
            ChangeRequestId::try_from(format!("{OPERATION}:machineAllowanceUnchanged")).unwrap()
        );
    }
}

#[test]
fn a_repeat_of_an_unchanged_operation_after_another_operation_flipped_the_pair_replays_it() {
    for (observed, state) in UNCHANGED_PAIRS {
        // Arrange: operation A found the pair already in `state`.
        let first = decide(
            &enrolled_facts(observed),
            Some(WorkspaceState::Active),
            &[],
            state,
        );
        let receipt = unchanged_receipt(&first).clone();
        // Operation B then moved the pair to the other state.
        let flipped = match state {
            MachineAllowanceState::Active => StoredAllowanceState::Withdrawn,
            MachineAllowanceState::Withdrawn => StoredAllowanceState::Active,
        };
        let workspace_id = workspace(50);

        // Act: A is repeated later.
        let replay = decide_workspace_allowance(
            &WorkspaceAllowanceRequest {
                operation: OPERATION,
                person: &person(),
                machine_id: &machine_id(),
                workspace_id: &workspace_id,
                state,
            },
            &WorkspaceAllowanceFacts {
                enrollment: &enrolled_facts(Some(flipped)),
                workspace: Some(WorkspaceState::Active),
                recorded: &[StoredOrganizationChange::MachineAllowanceUnchanged(
                    receipt.clone(),
                )],
                active_allowances: 1,
            },
            time(NOW_MS + 60_000),
            &CountingIds::new(),
        )
        .unwrap();
        // The same id reused for the other state conflicts without writing.
        let other_state = match state {
            MachineAllowanceState::Active => MachineAllowanceState::Withdrawn,
            MachineAllowanceState::Withdrawn => MachineAllowanceState::Active,
        };
        let reused = decide(
            &enrolled_facts(Some(flipped)),
            Some(WorkspaceState::Active),
            &[StoredOrganizationChange::MachineAllowanceUnchanged(receipt)],
            other_state,
        );

        // Assert: A answers its first result and leaves B's pair alone.
        assert_eq!(replay, Decided::unchanged(first.answer));
        assert_eq!(reused, conflict());
    }
}

#[test]
fn a_receipt_under_a_change_key_or_a_change_under_a_receipt_key_conflicts() {
    // Arrange: a stored record whose kind and key disagree.
    let first = decide(
        &enrolled_facts(Some(StoredAllowanceState::Active)),
        Some(WorkspaceState::Active),
        &[],
        MachineAllowanceState::Active,
    );
    let receipt = unchanged_receipt(&first).clone();
    let mut change_keyed = receipt.clone();
    change_keyed.request_id =
        ChangeRequestId::try_from(format!("{OPERATION}:machineAllowanceChanged")).unwrap();

    // Act
    let decided = [
        StoredOrganizationChange::MachineAllowanceUnchanged(change_keyed),
        StoredOrganizationChange::MachineAllowanceChanged(receipt),
    ]
    .map(|recorded| {
        decide(
            &enrolled_facts(Some(StoredAllowanceState::Active)),
            Some(WorkspaceState::Active),
            &[recorded],
            MachineAllowanceState::Active,
        )
    });

    // Assert
    for decided in decided {
        assert_eq!(decided, conflict());
    }
}

#[test]
fn a_repeat_of_the_operation_replays_its_first_result_and_a_different_change_conflicts() {
    // Arrange
    let first = decide(
        &enrolled_facts(None),
        Some(WorkspaceState::Active),
        &[],
        MachineAllowanceState::Active,
    );
    let (record, _) = single_change(&first);
    let recorded = |change: MachineAllowanceChange| {
        vec![StoredOrganizationChange::MachineAllowanceChanged(change)]
    };
    let mut other_state = record.clone();
    other_state.state = MachineAllowanceState::Withdrawn;
    let mut other_person = record.clone();
    other_person.origin = OrganizationChangeOrigin::Person {
        person_id: "018f1111-2222-7000-8000-000000000099".to_owned(),
        permission_checked: "workspaceAdmin:allowMachine".to_owned(),
    };
    let mut other_machine = record.clone();
    other_machine.machine_id = "018f1111-2222-7000-8000-000000000098".parse().unwrap();
    // A batch that changed this very pair under the operation id, keyed per workspace.
    let mut batch_key = record.clone();
    batch_key.request_id = ChangeRequestId::try_from(format!(
        "{OPERATION}:machineAllowanceChanged:{}",
        workspace(50).as_str()
    ))
    .unwrap();
    let revocation = StoredOrganizationChange::TargetedChange(OrganizationChangeRecord {
        id: "018f1111-2222-7000-8000-000000000097".parse().unwrap(),
        request_id: ChangeRequestId::try_from(format!(
            "{OPERATION}:machineRevoked:018f1111-2222-7000-8000-000000000096"
        ))
        .unwrap(),
        kind: OrganizationChangeKind::MachineRevoked,
        origin: person_origin(MachineAllowanceState::Withdrawn),
        target_id: "018f1111-2222-7000-8000-000000000096".to_owned(),
        created_at_millis: record.created_at_millis,
    });

    // Act
    let replay = decide(
        &enrolled_facts(Some(StoredAllowanceState::Active)),
        Some(WorkspaceState::Active),
        &recorded(record.clone()),
        MachineAllowanceState::Active,
    );
    let conflicts = [
        recorded(other_state),
        recorded(other_person),
        recorded(other_machine),
        recorded(batch_key),
        vec![revocation.clone()],
        vec![
            StoredOrganizationChange::MachineAllowanceChanged(record.clone()),
            revocation,
        ],
    ]
    .map(|recorded| {
        decide(
            &enrolled_facts(None),
            Some(WorkspaceState::Active),
            &recorded,
            MachineAllowanceState::Active,
        )
    });

    // Assert
    assert_eq!(
        replay,
        Decided::unchanged(WorkspaceAllowanceAnswer::Applied {
            state: MachineAllowanceState::Active,
            updated_at_ms: NOW_MS
        })
    );
    for decided in conflicts {
        assert_eq!(decided, conflict());
    }
}

#[test]
fn an_operation_id_reused_for_another_workspace_machine_or_state_conflicts_and_writes_nothing() {
    // Arrange: the operation allowed the fixture machine into workspace 50.
    let first = decide(
        &enrolled_facts(None),
        Some(WorkspaceState::Active),
        &[],
        MachineAllowanceState::Active,
    );
    let (record, _) = single_change(&first);
    let recorded = [StoredOrganizationChange::MachineAllowanceChanged(
        record.clone(),
    )];
    let mut other_machine = enrolled_facts(None);
    let other_id: MachineId = "018f1111-2222-7000-8000-000000000098".parse().unwrap();
    if let Some(machine) = other_machine.machine.as_mut() {
        machine.machine_id = other_id.clone();
    }

    // Act: the same operation id names another workspace, another machine,
    // another state, and all three at once.
    let other_workspace = decide_on(
        51,
        &enrolled_facts_on(51, None),
        Some(WorkspaceState::Active),
        &recorded,
        MachineAllowanceState::Active,
    );
    let other_state = decide(
        &enrolled_facts(Some(StoredAllowanceState::Active)),
        Some(WorkspaceState::Active),
        &recorded,
        MachineAllowanceState::Withdrawn,
    );
    let workspace_id = workspace(51);
    let all_three = decide_workspace_allowance(
        &WorkspaceAllowanceRequest {
            operation: OPERATION,
            person: &person(),
            machine_id: &other_id,
            workspace_id: &workspace_id,
            state: MachineAllowanceState::Withdrawn,
        },
        &WorkspaceAllowanceFacts {
            enrollment: &other_machine,
            workspace: Some(WorkspaceState::Active),
            recorded: &recorded,
            active_allowances: 1,
        },
        time(NOW_MS),
        &CountingIds::new(),
    )
    .unwrap();

    // Assert: each is refused before any id is minted or change planned.
    for decided in [other_workspace, other_state, all_three] {
        assert_eq!(decided, conflict());
    }
}

#[test]
fn missing_revoked_or_never_enrolled_machines_and_unusable_workspaces_are_refused() {
    // Arrange
    let mut missing = enrolled_facts(None);
    missing.machine = None;
    missing.current = None;
    let mut revoked = enrolled_facts(None);
    revoked.machine = Some(machine(3));
    revoked.current = None;
    let mut never_enrolled = enrolled_facts(None);
    never_enrolled.machine = Some(machine(0));
    never_enrolled.current = None;
    let cases = [
        (
            &missing,
            Some(WorkspaceState::Active),
            WorkspaceAllowanceRefusal::MachineNotFound,
        ),
        (
            &revoked,
            Some(WorkspaceState::Active),
            WorkspaceAllowanceRefusal::MachineRevoked,
        ),
        (
            &never_enrolled,
            Some(WorkspaceState::Active),
            WorkspaceAllowanceRefusal::MachineRevoked,
        ),
    ];
    let enrolled = enrolled_facts(None);

    // Act and Assert
    for (facts, workspace_state, refusal) in cases {
        for state in [
            MachineAllowanceState::Active,
            MachineAllowanceState::Withdrawn,
        ] {
            assert_eq!(
                decide(facts, workspace_state, &[], state),
                Decided::unchanged(WorkspaceAllowanceAnswer::Refused(refusal))
            );
        }
    }
    for state in [
        MachineAllowanceState::Active,
        MachineAllowanceState::Withdrawn,
    ] {
        assert_eq!(
            decide(&enrolled, None, &[], state),
            Decided::unchanged(WorkspaceAllowanceAnswer::Refused(
                WorkspaceAllowanceRefusal::WorkspaceNotFound
            ))
        );
    }
    for workspace_state in [WorkspaceState::Archiving, WorkspaceState::Archived] {
        assert_eq!(
            decide(
                &enrolled,
                Some(workspace_state),
                &[],
                MachineAllowanceState::Active
            ),
            Decided::unchanged(WorkspaceAllowanceAnswer::Refused(
                WorkspaceAllowanceRefusal::WorkspaceNotActive
            ))
        );
    }
}

#[test]
fn a_machine_can_still_be_withdrawn_from_a_workspace_being_archived() {
    // Arrange
    let facts = enrolled_facts(Some(StoredAllowanceState::Active));

    for workspace_state in [WorkspaceState::Archiving, WorkspaceState::Archived] {
        // Act
        let decided = decide(
            &facts,
            Some(workspace_state),
            &[],
            MachineAllowanceState::Withdrawn,
        );

        // Assert
        let (record, effect) = single_change(&decided);
        assert_eq!(record.state, MachineAllowanceState::Withdrawn);
        assert_eq!(
            effect,
            AllowanceEffect::Withdraw(allowance(50, StoredAllowanceState::Active).id)
        );
    }
}
