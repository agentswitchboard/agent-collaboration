use super::{
    MemberChangeRecord, MembershipCell, MembershipEffect, MembershipEvent, MembershipRefusal,
    WorkspaceMembershipMachine,
};
use state_machine_core::check_state_machine_transitions;
use workspace_model::workspace_membership::{
    MemberEventAction as Action, MemberEventOrigin as Origin, MembershipAddedVia,
    MembershipGeneration, WorkspaceRole,
};

const MANAGER: WorkspaceRole = WorkspaceRole::WorkspaceManager;
const OPERATOR: WorkspaceRole = WorkspaceRole::WorkspaceOperator;
const RESERVED: WorkspaceRole = WorkspaceRole::WorkspaceMember;

fn generation(value: i64) -> MembershipGeneration {
    MembershipGeneration::from_stored(value).unwrap()
}

fn active(role: WorkspaceRole, at: i64) -> MembershipCell {
    MembershipCell::Active {
        role,
        generation: generation(at),
        added_via: MembershipAddedVia::Invite,
    }
}

fn removed(role: WorkspaceRole, at: i64) -> MembershipCell {
    MembershipCell::Removed {
        role,
        generation: generation(at),
    }
}

fn record(
    action: Action,
    origin: Origin,
    prior_role: Option<WorkspaceRole>,
    new_role: Option<WorkspaceRole>,
) -> MembershipEffect {
    MembershipEffect::Changed(MemberChangeRecord {
        action,
        origin,
        prior_role,
        new_role,
    })
}

#[test]
fn the_machine_takes_exactly_its_declared_moves() {
    use MembershipEvent::{Add, ApproveJoin, Leave, OwnerSelfJoin, Remove, UpdateRole};
    let mut cases = Vec::new();
    for cell in [
        MembershipCell::Absent,
        removed(OPERATOR, 2),
        active(MANAGER, 1),
        active(OPERATOR, 1),
    ] {
        for event in [
            Add { role: OPERATOR },
            Add { role: MANAGER },
            ApproveJoin { role: OPERATOR },
            OwnerSelfJoin,
            UpdateRole {
                role: OPERATOR,
                other_org_active_managers: 1,
            },
            Remove {
                other_org_active_managers: 1,
            },
            Leave {
                other_org_active_managers: 1,
            },
        ] {
            cases.push((cell, event));
        }
    }
    assert_eq!(
        check_state_machine_transitions::<WorkspaceMembershipMachine>(cases),
        Ok(())
    );
}

/// Program design section 6: a re-add reactivates the same row at the next
/// generation; an Owner self-join promotes an operator; repeats are no-ops.
#[test]
fn joins_reactivate_at_the_next_generation_and_repeats_change_nothing() {
    let apply = WorkspaceMembershipMachine::apply;
    assert_eq!(
        apply(
            &removed(MANAGER, 4),
            MembershipEvent::Add { role: OPERATOR }
        ),
        Ok((
            active(OPERATOR, 5),
            record(Action::Added, Origin::Invite, None, Some(OPERATOR))
        ))
    );
    assert_eq!(
        apply(&MembershipCell::Absent, MembershipEvent::OwnerSelfJoin),
        Ok((
            MembershipCell::Active {
                role: MANAGER,
                generation: MembershipGeneration::FIRST,
                added_via: MembershipAddedVia::OwnerSelfJoin
            },
            record(
                Action::OwnerSelfJoined,
                Origin::OwnerSelfJoin,
                None,
                Some(MANAGER)
            )
        ))
    );
    assert_eq!(
        apply(&active(OPERATOR, 3), MembershipEvent::OwnerSelfJoin),
        Ok((
            MembershipCell::Active {
                role: MANAGER,
                generation: generation(3),
                added_via: MembershipAddedVia::OwnerSelfJoin
            },
            record(
                Action::OwnerSelfJoined,
                Origin::OwnerSelfJoin,
                Some(OPERATOR),
                Some(MANAGER)
            )
        ))
    );
    for (cell, event) in [
        (active(MANAGER, 2), MembershipEvent::OwnerSelfJoin),
        (active(OPERATOR, 2), MembershipEvent::Add { role: OPERATOR }),
        (
            active(OPERATOR, 2),
            MembershipEvent::UpdateRole {
                role: OPERATOR,
                other_org_active_managers: 0,
            },
        ),
    ] {
        assert_eq!(apply(&cell, event), Ok((cell, MembershipEffect::Unchanged)));
    }
}

#[test]
fn refusals_name_the_broken_rule() {
    let apply = WorkspaceMembershipMachine::apply;
    let last_manager = [
        MembershipEvent::Leave {
            other_org_active_managers: 0,
        },
        MembershipEvent::Remove {
            other_org_active_managers: 0,
        },
        MembershipEvent::UpdateRole {
            role: OPERATOR,
            other_org_active_managers: 0,
        },
    ];
    for event in last_manager {
        assert_eq!(
            apply(&active(MANAGER, 1), event),
            Err(MembershipRefusal::LastWorkspaceManager)
        );
        assert!(apply(&active(OPERATOR, 1), event).is_ok(), "{event:?}");
    }
    assert_eq!(
        apply(&active(MANAGER, 1), MembershipEvent::Add { role: OPERATOR }),
        Err(MembershipRefusal::AlreadyMember)
    );
    for cell in [MembershipCell::Absent, removed(OPERATOR, 1)] {
        assert_eq!(
            apply(&cell, MembershipEvent::Add { role: RESERVED }),
            Err(MembershipRefusal::RoleNotAssignable)
        );
        assert_eq!(
            apply(
                &cell,
                MembershipEvent::Leave {
                    other_org_active_managers: 3
                }
            ),
            Err(MembershipRefusal::TargetNotMember)
        );
    }
    let last = MembershipGeneration::from_stored(9_007_199_254_740_991).unwrap();
    assert_eq!(
        apply(
            &MembershipCell::Removed {
                role: OPERATOR,
                generation: last
            },
            MembershipEvent::OwnerSelfJoin
        ),
        Err(MembershipRefusal::GenerationExhausted)
    );
}

fn draw_role(case: &hegel::TestCase) -> WorkspaceRole {
    use hegel::generators as gs;
    case.draw(gs::sampled_from(vec![MANAGER, OPERATOR, RESERVED]))
}

fn draw_event(case: &hegel::TestCase) -> MembershipEvent {
    use hegel::generators as gs;
    let others = usize::from(case.draw(gs::integers::<u8>().max_value(2)));
    match case.draw(gs::integers::<u8>().max_value(5)) {
        0 => MembershipEvent::Add {
            role: draw_role(case),
        },
        1 => MembershipEvent::UpdateRole {
            role: draw_role(case),
            other_org_active_managers: others,
        },
        2 => MembershipEvent::Remove {
            other_org_active_managers: others,
        },
        3 => MembershipEvent::Leave {
            other_org_active_managers: others,
        },
        4 => MembershipEvent::OwnerSelfJoin,
        _ => MembershipEvent::ApproveJoin {
            role: draw_role(case),
        },
    }
}

/// Over any walk: the generation never falls and rises only on reactivation,
/// by exactly one; a change is recorded exactly when the row changes; the
/// reserved role is never held; and a manager stops managing only while
/// another org-active manager remains.
#[hegel::test(test_cases = 300)]
fn every_walk_keeps_the_membership_invariants(case: hegel::TestCase) {
    use hegel::generators as gs;
    let mut cell = MembershipCell::Absent;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(24)) {
        let event = draw_event(&case);
        let (next, effect) = match WorkspaceMembershipMachine::apply(&cell, event) {
            Ok(applied) => applied,
            Err(refusal) => {
                // A refusal leaves the cell as it was and is deterministic.
                assert_eq!(
                    WorkspaceMembershipMachine::apply(&cell, event).err(),
                    Some(refusal),
                    "{cell:?} {event:?}"
                );
                continue;
            }
        };
        assert_eq!(
            effect == MembershipEffect::Unchanged,
            next == cell,
            "{cell:?} {event:?}"
        );
        let generation_of = |cell: MembershipCell| match cell {
            MembershipCell::Absent => None,
            MembershipCell::Active { generation, .. }
            | MembershipCell::Removed { generation, .. } => Some(generation.get()),
        };
        match (cell, next) {
            (MembershipCell::Removed { .. }, MembershipCell::Active { .. }) => assert_eq!(
                generation_of(next),
                generation_of(cell).map(|value| value + 1)
            ),
            (MembershipCell::Absent, _) => assert_eq!(generation_of(next), Some(1)),
            _ => assert_eq!(generation_of(next), generation_of(cell)),
        }
        if let MembershipCell::Active { role, .. } = next {
            assert!(role.is_assignable(), "{next:?}");
        }
        let manager_before = matches!(cell, MembershipCell::Active { role: MANAGER, .. });
        let manager_after = matches!(next, MembershipCell::Active { role: MANAGER, .. });
        let others = match event {
            MembershipEvent::UpdateRole {
                other_org_active_managers,
                ..
            }
            | MembershipEvent::Remove {
                other_org_active_managers,
            }
            | MembershipEvent::Leave {
                other_org_active_managers,
            } => other_org_active_managers,
            MembershipEvent::Add { .. }
            | MembershipEvent::OwnerSelfJoin
            | MembershipEvent::ApproveJoin { .. } => 1,
        };
        if manager_before && !manager_after {
            assert!(others > 0, "{cell:?} {event:?}");
        }
        cell = next;
    }
}
