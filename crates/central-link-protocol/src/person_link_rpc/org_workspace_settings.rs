//! Org-level workspace settings (`data-and-access-spec` DA-R4,
//! `workspace-collaboration/D9`): a `ManageOrgWorkspaceSettings` holder renames,
//! describes or archives a workspace without joining it. The reply carries only
//! directory metadata, never anything about private join activity.

use super::person_wire_codec::{person_wire_record, person_wire_union};
use super::{OrganizationWorkspace, WorkspaceCreateDescription, WorkspaceCreateName};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use workspace_ids::{RequestId, WorkspaceId};

/// The Person link call that carries [`UpdateOrgWorkspaceSettings`].
pub struct UpdateOrgWorkspaceSettingsRpc;

impl IndependentReplyRpc for UpdateOrgWorkspaceSettingsRpc {}

impl Rpc for UpdateOrgWorkspaceSettingsRpc {
    type Target = OrganizationId;
    type Request = UpdateOrgWorkspaceSettings;
    type Reply = UpdateOrgWorkspaceSettingsReply;
}

person_wire_union! {
    tag = "patch";
    /// An explicit change to one optional field.
    pub enum FieldPatch<T> {
        Unchanged {},
        Set { value: T },
        Clear {},
    }
}

/// The directory state an org settings update moves a workspace to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrgWorkspaceTargetState {
    Active,
    Archived,
}

person_wire_record! {
    /// One org settings update (2FA within 900 s). `name` and `targetState`
    /// are null when unchanged; a patch changing nothing is refused `emptyPatch`.
    /// Names and descriptions have the same bounds as at creation.
    pub struct UpdateOrgWorkspaceSettings {
        pub operation_id: RequestId,
        pub workspace_id: WorkspaceId,
        pub name: Option<WorkspaceCreateName> => "Option::deserialize",
        pub description: FieldPatch<WorkspaceCreateDescription>,
        pub target_state: Option<OrgWorkspaceTargetState> => "Option::deserialize",
    }
}

person_wire_union! {
    tag = "result";
    /// The answer to one `UpdateOrgWorkspaceSettings`.
    pub enum UpdateOrgWorkspaceSettingsReply {
        Updated { workspace: OrganizationWorkspace },
        Refused { reason: UpdateOrgWorkspaceSettingsRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    /// Why Central refused an org settings update.
    pub enum UpdateOrgWorkspaceSettingsRefusal {
        NotPermitted {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        WorkspaceNotFound {},
        EmptyPatch {},
        NameInUse {},
        InvalidStateTransition {},
        OperationConflict {},
    }
}

#[cfg(test)]
#[path = "org_workspace_settings_test.rs"]
mod tests;
