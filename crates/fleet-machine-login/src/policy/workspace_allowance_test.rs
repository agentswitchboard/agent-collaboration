use super::*;
use crate::policy::policy_fixture::{
    ALLOWANCE_UPDATED_AT_MS, CountingIds, NOW_MS, NOW_S, allowance, enrolled, facts, machine,
    machine_id, person, time, workspace,
};
use crate::policy::{AllowanceEffect, StoredAllowanceState};
use fleet_signin::organization_change::ChangeRequestId;

const OPERATION: &str = "personLink:018f1111-2222-7000-8000-000000000077";

fn enrolled_facts(pair: Option<StoredAllowanceState>) -> EnrollmentFacts {
    let current = enrolled(60, 2, NOW_S);
    let mut facts = facts(current.clone(), Some(current), 3);
    facts.allowances =
        AllowanceInputs::Selected([(workspace(50), pair.map(|state| allowance(50, state)))].into());
    facts
}

fn decide(
    enrollment: &EnrollmentFacts,
    workspace_state: Option<WorkspaceState>,
    prior: Option<PriorAllowanceChange>,
    state: MachineAllowanceState,
) -> Decided<WorkspaceAllowanceAnswer> {
    let workspace_id = workspace(50);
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
        prior,
    };
    decide_workspace_allowance(&request, &facts, time(NOW_MS), &CountingIds::new()).unwrap()
}

fn person_origin(state: MachineAllowanceState) -> OrganizationChangeOrigin {
    OrganizationChangeOrigin::Person {
        person_id: person().as_str().to_owned(),
        permission_checked: workspace_allowance_permission(state).to_owned(),
    }
}

fn single_change(
    decided: &Decided<WorkspaceAllowanceAnswer>,
) -> (&MachineAllowanceChange, AllowanceEffect) {
    let [EnrollmentChange::RecordAllowance { record, effect }] = decided.changes.as_slice() else {
        panic!("expected one allowance change, got {:?}", decided.changes);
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
            None,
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
        assert_eq!(
            record.request_id,
            ChangeRequestId::try_from(format!(
                "{OPERATION}:machineAllowanceChanged:{}",
                workspace(50).as_str()
            ))
            .unwrap()
        );
    }
}

#[test]
fn a_pair_already_in_the_requested_state_writes_nothing_and_reports_its_stored_time() {
    // Arrange
    let cases = [
        (
            Some(StoredAllowanceState::Active),
            MachineAllowanceState::Active,
            ALLOWANCE_UPDATED_AT_MS,
        ),
        (
            Some(StoredAllowanceState::Withdrawn),
            MachineAllowanceState::Withdrawn,
            ALLOWANCE_UPDATED_AT_MS,
        ),
        // Withdrawing a pair that was never allowed records nothing.
        (None, MachineAllowanceState::Withdrawn, NOW_MS),
    ];

    for (observed, state, updated_at_ms) in cases {
        // Act
        let decided = decide(
            &enrolled_facts(observed),
            Some(WorkspaceState::Active),
            None,
            state,
        );

        // Assert
        assert_eq!(
            decided,
            Decided::unchanged(WorkspaceAllowanceAnswer::Applied {
                state,
                updated_at_ms
            })
        );
    }
}

#[test]
fn a_repeat_of_the_operation_replays_its_first_result_and_a_different_change_conflicts() {
    // Arrange
    let first = decide(
        &enrolled_facts(None),
        Some(WorkspaceState::Active),
        None,
        MachineAllowanceState::Active,
    );
    let (record, _) = single_change(&first);
    let recorded = || PriorAllowanceChange::Allowance(record.clone());
    let mut other_state = record.clone();
    other_state.state = MachineAllowanceState::Withdrawn;
    let mut other_person = record.clone();
    other_person.origin = OrganizationChangeOrigin::Person {
        person_id: "018f1111-2222-7000-8000-000000000099".to_owned(),
        permission_checked: "workspaceAdmin:allowMachine".to_owned(),
    };
    let mut other_machine = record.clone();
    other_machine.machine_id = "018f1111-2222-7000-8000-000000000098".parse().unwrap();

    // Act
    let replay = decide(
        &enrolled_facts(Some(StoredAllowanceState::Active)),
        Some(WorkspaceState::Active),
        Some(recorded()),
        MachineAllowanceState::Active,
    );
    let conflicts = [
        PriorAllowanceChange::Allowance(other_state),
        PriorAllowanceChange::Allowance(other_person),
        PriorAllowanceChange::Allowance(other_machine),
        PriorAllowanceChange::OtherKind,
    ]
    .map(|prior| {
        decide(
            &enrolled_facts(None),
            Some(WorkspaceState::Active),
            Some(prior),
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
        assert_eq!(
            decided,
            Decided::unchanged(WorkspaceAllowanceAnswer::Refused(
                WorkspaceAllowanceRefusal::Conflict
            ))
        );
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
                decide(facts, workspace_state, None, state),
                Decided::unchanged(WorkspaceAllowanceAnswer::Refused(refusal))
            );
        }
    }
    for state in [
        MachineAllowanceState::Active,
        MachineAllowanceState::Withdrawn,
    ] {
        assert_eq!(
            decide(&enrolled, None, None, state),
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
                None,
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
            None,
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
