//! The badged page `ListOrganizationWorkspaces` answers
//! (`workspace-collaboration/DEL-04`, `data-and-access-spec` DA-E2, DA-R1).
//! Only the list carries the caller's membership; create, lookup and org
//! settings keep the plain `OrganizationWorkspace`.

use super::OrganizationWorkspace;
use super::person_wire_codec::person_wire_record;
use serde::{Deserialize, Serialize};
use workspace_ids::WorkspaceId;
use workspace_model::workspace_membership::WorkspaceRole;

/// The caller's own standing in one listed workspace, resolved from their
/// active role (`initiative/D123`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum CallerWorkspaceMembership {
    ActiveManager,
    ActiveOperator,
    /// The reserved board-only preset; never assigned in M2b.
    ActiveMember,
    NotMember,
}

impl CallerWorkspaceMembership {
    /// The badge for an active role, or `NotMember` without one.
    #[must_use]
    pub const fn for_active_role(role: Option<WorkspaceRole>) -> Self {
        match role {
            Some(WorkspaceRole::WorkspaceManager) => Self::ActiveManager,
            Some(WorkspaceRole::WorkspaceOperator) => Self::ActiveOperator,
            Some(WorkspaceRole::WorkspaceMember) => Self::ActiveMember,
            None => Self::NotMember,
        }
    }
}

person_wire_record! {
    /// One listed workspace and the caller's membership in it.
    pub struct OrganizationWorkspaceListEntry {
        pub workspace: OrganizationWorkspace,
        pub caller_membership: CallerWorkspaceMembership,
    }
}

person_wire_record! {
    /// One page of the workspaces the caller may see, in workspace order.
    pub struct OrganizationWorkspacePage {
        pub workspaces: Vec<OrganizationWorkspaceListEntry>,
        pub next: Option<WorkspaceId> => "Option::deserialize",
    }
}
