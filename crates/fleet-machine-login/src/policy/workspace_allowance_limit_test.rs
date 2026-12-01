//! The per-machine allowance limit: a person may keep or drop a workspace at
//! the limit, but not add one.
use super::tests::{decide_counted, enrolled_facts, single_change, unchanged_receipt};
use super::*;
use crate::policy::policy_fixture::{NOW_MS, allowance};
use crate::policy::{AllowanceEffect, MAX_ACTIVE_ALLOWANCES_PER_MACHINE, StoredAllowanceState};

#[test]
fn a_machine_at_the_allowance_limit_is_refused_one_more_but_may_keep_or_drop_one() {
    // Arrange
    let at_limit = MAX_ACTIVE_ALLOWANCES_PER_MACHINE;
    let activations = [
        (None, AllowanceEffect::Insert),
        (
            Some(StoredAllowanceState::Withdrawn),
            AllowanceEffect::Reactivate(allowance(50, StoredAllowanceState::Withdrawn).id),
        ),
    ];
    let decide = |observed, state, active| {
        decide_counted(
            50,
            &enrolled_facts(observed),
            Some(WorkspaceState::Active),
            &[],
            state,
            active,
        )
    };

    for (observed, effect) in activations {
        // Act
        let refused = decide(observed, MachineAllowanceState::Active, at_limit);
        let under = decide(observed, MachineAllowanceState::Active, at_limit - 1);

        // Assert: refused with no writes; one under the limit still activates.
        assert_eq!(
            refused,
            Decided::unchanged(WorkspaceAllowanceAnswer::Refused(
                WorkspaceAllowanceRefusal::AllowanceLimitReached
            ))
        );
        assert_eq!(single_change(&under).1, effect);
    }
    let active = Some(StoredAllowanceState::Active);
    let keep = decide(active, MachineAllowanceState::Active, at_limit);
    let drop = decide(active, MachineAllowanceState::Withdrawn, at_limit);
    let applied = |state| WorkspaceAllowanceAnswer::Applied {
        state,
        updated_at_ms: NOW_MS,
    };
    assert_eq!(keep.answer, applied(MachineAllowanceState::Active));
    unchanged_receipt(&keep);
    assert_eq!(drop.answer, applied(MachineAllowanceState::Withdrawn));
    assert!(matches!(
        single_change(&drop).1,
        AllowanceEffect::Withdraw(_)
    ));
}
