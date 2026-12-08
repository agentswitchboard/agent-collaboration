#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The lifecycle of one person's membership row in one workspace
//! (`workspace-collaboration/DEL-04`, program design section 2). Pure: the
//! caller reads the row and the live count of other org-active Workspace
//! Managers, and this machine decides the next row and the audit record.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::workspace_membership::{
    MemberEventAction, MemberEventOrigin, MembershipAddedVia, MembershipGeneration, WorkspaceRole,
};

/// One person's row in one workspace, or its absence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MembershipCell {
    Absent,
    Active {
        role: WorkspaceRole,
        generation: MembershipGeneration,
        added_via: MembershipAddedVia,
    },
    Removed {
        role: WorkspaceRole,
        generation: MembershipGeneration,
    },
}

/// What happens to the row. Each count is of the *other* Workspace Managers
/// who are active in the workspace and active in the organization.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MembershipEvent {
    /// An active Workspace Manager adds the person.
    Add {
        role: WorkspaceRole,
    },
    UpdateRole {
        role: WorkspaceRole,
        other_org_active_managers: usize,
    },
    Remove {
        other_org_active_managers: usize,
    },
    Leave {
        other_org_active_managers: usize,
    },
    /// An Org Owner joins as Workspace Manager.
    OwnerSelfJoin,
    /// A Workspace Manager approved the person's Ask-to-Join request.
    ApproveJoin {
        role: WorkspaceRole,
    },
}

/// The audit record a changed row writes to `workspace_member_events`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemberChangeRecord {
    pub action: MemberEventAction,
    pub origin: MemberEventOrigin,
    pub prior_role: Option<WorkspaceRole>,
    pub new_role: Option<WorkspaceRole>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MembershipEffect {
    /// The row already says this; nothing is written.
    Unchanged,
    Changed(MemberChangeRecord),
}

/// Why the machine refused an event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MembershipRefusal {
    /// The person is already an active member with a different role.
    AlreadyMember,
    /// The person is not an active member.
    TargetNotMember,
    /// The change would leave no org-active Workspace Manager.
    LastWorkspaceManager,
    /// The reserved `workspace_member` role is not assignable in M2b.
    RoleNotAssignable,
    /// Reactivation would pass the largest safe generation.
    GenerationExhausted,
}

impl StateTag for MembershipCell {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Active { .. } => "active",
            Self::Removed { .. } => "removed",
        }
    }

    fn is_terminal(&self) -> bool {
        match self {
            Self::Absent | Self::Active { .. } | Self::Removed { .. } => false,
        }
    }
}

impl EventTag for MembershipEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Add { .. } => "add",
            Self::UpdateRole { .. } => "updateRole",
            Self::Remove { .. } => "remove",
            Self::Leave { .. } => "leave",
            Self::OwnerSelfJoin => "ownerSelfJoin",
            Self::ApproveJoin { .. } => "approveJoin",
        }
    }
}

impl RefusalTag for MembershipRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyMember => "alreadyMember",
            Self::TargetNotMember => "targetNotMember",
            Self::LastWorkspaceManager => "lastWorkspaceManager",
            Self::RoleNotAssignable => "roleNotAssignable",
            Self::GenerationExhausted => "generationExhausted",
        }
    }
}

/// The membership machine.
pub struct WorkspaceMembershipMachine;

impl WorkspaceMembershipMachine {
    /// Apply one event, flattening the machine's refusals.
    pub fn apply(
        cell: &MembershipCell,
        event: MembershipEvent,
    ) -> Result<(MembershipCell, MembershipEffect), MembershipRefusal> {
        match <Self as StateMachine>::transition(cell, event) {
            Ok((next, mut effects)) => {
                Ok((next, effects.pop().unwrap_or(MembershipEffect::Unchanged)))
            }
            Err(TransitionError::Domain(refusal)) => Err(refusal),
            Err(TransitionError::NotAllowed { .. } | TransitionError::Stale) => {
                Err(MembershipRefusal::TargetNotMember)
            }
        }
    }
}

type Outcome = StateMachineResult<WorkspaceMembershipMachine>;

fn assignable(role: WorkspaceRole) -> Result<(), TransitionError<MembershipRefusal>> {
    if role.is_assignable() {
        Ok(())
    } else {
        Err(TransitionError::Domain(
            MembershipRefusal::RoleNotAssignable,
        ))
    }
}

/// A manager may stop managing only while another org-active manager remains.
fn keeps_a_manager(
    role: WorkspaceRole,
    next_role: Option<WorkspaceRole>,
    other_org_active_managers: usize,
) -> Result<(), TransitionError<MembershipRefusal>> {
    let stops_managing = role == WorkspaceRole::WorkspaceManager
        && next_role != Some(WorkspaceRole::WorkspaceManager);
    if stops_managing && other_org_active_managers == 0 {
        Err(TransitionError::Domain(
            MembershipRefusal::LastWorkspaceManager,
        ))
    } else {
        Ok(())
    }
}

fn changed(
    next: MembershipCell,
    action: MemberEventAction,
    origin: MemberEventOrigin,
    prior_role: Option<WorkspaceRole>,
    new_role: Option<WorkspaceRole>,
) -> Outcome {
    Ok((
        next,
        vec![MembershipEffect::Changed(MemberChangeRecord {
            action,
            origin,
            prior_role,
            new_role,
        })],
    ))
}

/// The generation a joining row takes: the first, or the next after removal.
fn joining_generation(
    cell: &MembershipCell,
) -> Result<MembershipGeneration, TransitionError<MembershipRefusal>> {
    match cell {
        MembershipCell::Absent => Ok(MembershipGeneration::FIRST),
        MembershipCell::Removed { generation, .. } => generation
            .next()
            .map_err(|_| TransitionError::Domain(MembershipRefusal::GenerationExhausted)),
        MembershipCell::Active { generation, .. } => Ok(*generation),
    }
}

impl StateMachine for WorkspaceMembershipMachine {
    type State = MembershipCell;
    type Event = MembershipEvent;
    type Effect = MembershipEffect;
    type Error = MembershipRefusal;

    fn transition(cell: &MembershipCell, event: MembershipEvent) -> Outcome {
        use MemberEventAction as Action;
        use MemberEventOrigin as Origin;
        use MembershipCell::{Absent, Active, Removed};
        use MembershipEvent::{Add, ApproveJoin, Leave, OwnerSelfJoin, Remove, UpdateRole};
        let manager = WorkspaceRole::WorkspaceManager;
        match (*cell, event) {
            (Absent | Removed { .. }, Add { role }) => {
                assignable(role)?;
                let next = Active {
                    role,
                    generation: joining_generation(cell)?,
                    added_via: MembershipAddedVia::Invite,
                };
                changed(next, Action::Added, Origin::Invite, None, Some(role))
            }
            (Absent | Removed { .. }, ApproveJoin { role }) => {
                assignable(role)?;
                let next = Active {
                    role,
                    generation: joining_generation(cell)?,
                    added_via: MembershipAddedVia::JoinRequestApproved,
                };
                changed(
                    next,
                    Action::Added,
                    Origin::JoinRequestApproved,
                    None,
                    Some(role),
                )
            }
            (Absent | Removed { .. }, OwnerSelfJoin) => {
                let next = Active {
                    role: manager,
                    generation: joining_generation(cell)?,
                    added_via: MembershipAddedVia::OwnerSelfJoin,
                };
                changed(
                    next,
                    Action::OwnerSelfJoined,
                    Origin::OwnerSelfJoin,
                    None,
                    Some(manager),
                )
            }
            (Absent | Removed { .. }, UpdateRole { .. } | Remove { .. } | Leave { .. }) => {
                Err(TransitionError::Domain(MembershipRefusal::TargetNotMember))
            }
            (Active { role: current, .. }, Add { role }) => {
                assignable(role)?;
                if current == role {
                    Ok((*cell, vec![MembershipEffect::Unchanged]))
                } else {
                    Err(TransitionError::Domain(MembershipRefusal::AlreadyMember))
                }
            }
            (Active { .. }, ApproveJoin { .. }) => {
                Err(TransitionError::Domain(MembershipRefusal::AlreadyMember))
            }
            (
                Active {
                    role: current,
                    generation,
                    added_via,
                },
                UpdateRole {
                    role,
                    other_org_active_managers,
                },
            ) => {
                assignable(role)?;
                if current == role {
                    return Ok((*cell, vec![MembershipEffect::Unchanged]));
                }
                keeps_a_manager(current, Some(role), other_org_active_managers)?;
                let next = Active {
                    role,
                    generation,
                    added_via,
                };
                changed(
                    next,
                    Action::RoleUpdated,
                    Origin::ManagerAction,
                    Some(current),
                    Some(role),
                )
            }
            (
                Active {
                    role, generation, ..
                },
                Remove {
                    other_org_active_managers,
                },
            ) => {
                keeps_a_manager(role, None, other_org_active_managers)?;
                let next = Removed { role, generation };
                changed(
                    next,
                    Action::Removed,
                    Origin::ManagerAction,
                    Some(role),
                    None,
                )
            }
            (
                Active {
                    role, generation, ..
                },
                Leave {
                    other_org_active_managers,
                },
            ) => {
                keeps_a_manager(role, None, other_org_active_managers)?;
                let next = Removed { role, generation };
                changed(next, Action::Left, Origin::SelfLeave, Some(role), None)
            }
            (
                Active {
                    role, generation, ..
                },
                OwnerSelfJoin,
            ) => {
                if role == manager {
                    return Ok((*cell, vec![MembershipEffect::Unchanged]));
                }
                let next = Active {
                    role: manager,
                    generation,
                    added_via: MembershipAddedVia::OwnerSelfJoin,
                };
                changed(
                    next,
                    Action::OwnerSelfJoined,
                    Origin::OwnerSelfJoin,
                    Some(role),
                    Some(manager),
                )
            }
        }
    }

    fn transitions() -> &'static [Transition] {
        const fn moved(from: &'static str, event: &'static str, to: &'static str) -> Transition {
            Transition {
                from,
                event,
                to,
                terminal: false,
            }
        }
        const TABLE: &[Transition] = &[
            moved("absent", "add", "active"),
            moved("absent", "approveJoin", "active"),
            moved("absent", "ownerSelfJoin", "active"),
            moved("removed", "add", "active"),
            moved("removed", "approveJoin", "active"),
            moved("removed", "ownerSelfJoin", "active"),
            moved("active", "add", "active"),
            moved("active", "updateRole", "active"),
            moved("active", "remove", "removed"),
            moved("active", "leave", "removed"),
            moved("active", "ownerSelfJoin", "active"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "workspace_membership_machine_test.rs"]
mod tests;
