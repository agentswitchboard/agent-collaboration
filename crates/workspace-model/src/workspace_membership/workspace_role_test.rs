use super::{WorkspacePermission as Permission, WorkspaceRole};

/// D123 presets: managers run the workspace, operators work in it with
/// machines and approvals, and the reserved member preset gets board and bots
/// without machines.
#[test]
fn each_role_resolves_to_its_designed_permissions() {
    use Permission::{
        ApproveSessionJoin, ApproveToolCalls, DriveSessions, ManageWorkspace, ReadSessions,
        UseBoard, UseMachines, UseWorkspaceBots, ViewWorkspace,
    };
    let granted = |role: WorkspaceRole| role.permissions().iter().collect::<Vec<_>>();
    assert_eq!(
        granted(WorkspaceRole::WorkspaceManager),
        Permission::ALL.to_vec()
    );
    assert_eq!(
        granted(WorkspaceRole::WorkspaceOperator),
        [
            ViewWorkspace,
            UseBoard,
            UseWorkspaceBots,
            UseMachines,
            ApproveToolCalls,
            ReadSessions,
            DriveSessions,
        ]
    );
    // The reserved member preset works without machines, so it neither reads
    // nor drives sessions (D123).
    for permission in [ReadSessions, DriveSessions] {
        assert!(
            !WorkspaceRole::WorkspaceMember
                .permissions()
                .contains(permission),
            "{permission:?}"
        );
    }
    assert_eq!(
        granted(WorkspaceRole::WorkspaceMember),
        [ViewWorkspace, UseBoard, UseWorkspaceBots]
    );
    for role in [
        WorkspaceRole::WorkspaceOperator,
        WorkspaceRole::WorkspaceMember,
    ] {
        assert!(!role.permissions().contains(ManageWorkspace), "{role:?}");
        assert!(!role.permissions().contains(ApproveSessionJoin), "{role:?}");
    }
    assert!(
        !WorkspaceRole::WorkspaceMember
            .permissions()
            .contains(UseMachines)
    );
}

#[test]
fn only_manager_and_operator_are_assignable_in_m2b() {
    let assignable: Vec<_> = WorkspaceRole::ALL
        .iter()
        .copied()
        .filter(|role| role.is_assignable())
        .collect();
    assert_eq!(
        assignable,
        [
            WorkspaceRole::WorkspaceManager,
            WorkspaceRole::WorkspaceOperator
        ]
    );
}

/// Roles are ordered by authority: every permission a lesser preset holds, a
/// greater preset holds too, so no promotion ever loses a capability.
#[test]
fn presets_nest_from_member_to_operator_to_manager() {
    let ladder = [
        WorkspaceRole::WorkspaceMember,
        WorkspaceRole::WorkspaceOperator,
        WorkspaceRole::WorkspaceManager,
    ];
    for pair in ladder.windows(2) {
        let (lesser, greater) = (pair[0].permissions(), pair[1].permissions());
        for permission in lesser.iter() {
            assert!(greater.contains(permission), "{pair:?} {permission:?}");
        }
        assert_ne!(lesser, greater, "{pair:?}");
    }
}
