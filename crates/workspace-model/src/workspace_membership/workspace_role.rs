//! Workspace roles resolve to concrete workspace permissions in one place
//! (`initiative/D123`). Central handlers check a `WorkspacePermission`, never a
//! role. Organization roles and policies (`AllowMachine`, timed leases, 2FA
//! step-up) are separate owners and do not appear here.

use super::stored_codes::stored_code;

stored_code! {
    /// A person's preset inside one workspace, distinct from their organization role.
    pub enum WorkspaceRole {
        /// Runs the workspace: membership, join requests, machines, bots and
        /// collaborations, and everything an operator can do.
        WorkspaceManager => "workspace_manager",
        /// Works in the workspace: reads and drives sessions on its machines,
    /// approvals, board and bots.
        WorkspaceOperator => "workspace_operator",
        /// Reserved (D123): board and Workspace Bot access without machines.
        /// Not assignable in M2b.
        WorkspaceMember => "workspace_member",
    }
}

impl WorkspaceRole {
    /// The one resolver from role to permissions (D123).
    #[must_use]
    pub const fn permissions(self) -> WorkspacePermissionSet {
        use WorkspacePermission::{
            ApproveSessionJoin, ApproveToolCalls, DriveSessions, ManageWorkspace, ReadSessions,
            UseBoard, UseMachines, UseWorkspaceBots, ViewWorkspace,
        };
        match self {
            Self::WorkspaceManager => WorkspacePermissionSet::of(&[
                ViewWorkspace,
                UseBoard,
                UseWorkspaceBots,
                UseMachines,
                ApproveToolCalls,
                ApproveSessionJoin,
                ManageWorkspace,
                ReadSessions,
                DriveSessions,
            ]),
            Self::WorkspaceOperator => WorkspacePermissionSet::of(&[
                ViewWorkspace,
                UseBoard,
                UseWorkspaceBots,
                UseMachines,
                ApproveToolCalls,
                ReadSessions,
                DriveSessions,
            ]),
            Self::WorkspaceMember => {
                WorkspacePermissionSet::of(&[ViewWorkspace, UseBoard, UseWorkspaceBots])
            }
        }
    }

    /// Whether M2b may assign this role. The reserved preset stays in the enum
    /// and the specification so stored rows and wire values stay closed.
    #[must_use]
    pub const fn is_assignable(self) -> bool {
        match self {
            Self::WorkspaceManager | Self::WorkspaceOperator => true,
            Self::WorkspaceMember => false,
        }
    }
}

/// One concrete thing a workspace member may do, checked by Central handlers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum WorkspacePermission {
    /// Read the workspace's roster and directory entry.
    ViewWorkspace,
    /// Read and post on the workspace board.
    UseBoard,
    /// Use the workspace's Workspace Bots and read their approvals.
    UseWorkspaceBots,
    /// Create and drive sessions on machines allowed into the workspace.
    UseMachines,
    /// Decide live provider approvals and questions raised in the workspace.
    ApproveToolCalls,
    /// Decide requests to join a running session (`initiative/D118`).
    ApproveSessionJoin,
    /// Change membership, decide join requests, allow machines, register bots
    /// and govern collaborations.
    ManageWorkspace,
    /// List and read the workspace's sessions on machines allowed into it
    /// (`sessions/R57`). Neither an organization role nor having created a
    /// session stands in for it.
    ReadSessions,
    /// Drive the workspace's sessions on machines allowed into it
    /// (`sessions/R58`, the person ticket).
    DriveSessions,
}

impl WorkspacePermission {
    /// Every permission, in declaration order.
    pub const ALL: [Self; 9] = [
        Self::ViewWorkspace,
        Self::UseBoard,
        Self::UseWorkspaceBots,
        Self::UseMachines,
        Self::ApproveToolCalls,
        Self::ApproveSessionJoin,
        Self::ManageWorkspace,
        Self::ReadSessions,
        Self::DriveSessions,
    ];

    const fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// The permissions one role resolves to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkspacePermissionSet(u16);

impl WorkspacePermissionSet {
    const fn of(permissions: &[WorkspacePermission]) -> Self {
        let mut bits = 0;
        let mut remaining = permissions;
        while let [permission, rest @ ..] = remaining {
            bits |= permission.bit();
            remaining = rest;
        }
        Self(bits)
    }

    #[must_use]
    pub const fn contains(self, permission: WorkspacePermission) -> bool {
        self.0 & permission.bit() != 0
    }

    /// The granted permissions, in declaration order.
    pub fn iter(self) -> impl Iterator<Item = WorkspacePermission> {
        WorkspacePermission::ALL
            .into_iter()
            .filter(move |permission| self.contains(*permission))
    }
}

#[cfg(test)]
#[path = "workspace_role_test.rs"]
mod tests;
