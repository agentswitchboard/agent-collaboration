//! Complete choices for the authenticated machine. No caller-selected target.
use crate::person_link_rpc::MAX_ACTIVE_ALLOWANCES_PER_MACHINE;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use workspace_ids::WorkspaceId;
use workspace_model::ResourceName;

pub struct ReadMachineWorkspacesRpc;
impl Rpc for ReadMachineWorkspacesRpc {
    type Target = fleet_identity_protocol::OrganizationId;
    type Request = ReadMachineWorkspaces;
    type Reply = MachineWorkspacesReply;
}
impl IndependentReplyRpc for ReadMachineWorkspacesRpc {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadMachineWorkspaces {}

impl<'de> Deserialize<'de> for ReadMachineWorkspaces {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Empty {}
        let _: Empty = crate::link_typed_calls::named_map(input)?;
        Ok(Self {})
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineWorkspace {
    pub workspace_id: WorkspaceId,
    pub name: ResourceName,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum MachineWorkspacesReply {
    Answered {
        #[serde(deserialize_with = "ordered_workspaces")]
        workspaces: Vec<MachineWorkspace>,
    },
    Revoked {},
}

pub fn valid_workspace_list(items: &[MachineWorkspace]) -> bool {
    items.len() <= MAX_ACTIVE_ALLOWANCES_PER_MACHINE
        && items
            .windows(2)
            .all(|pair| matches!(pair,[a,b] if a.workspace_id.as_str() < b.workspace_id.as_str()))
}

fn ordered_workspaces<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Vec<MachineWorkspace>, D::Error> {
    let items = Vec::deserialize(input)?;
    if !valid_workspace_list(&items) {
        return Err(D::Error::custom(
            "expected at most 512 workspaces in strict id order",
        ));
    }
    Ok(items)
}

#[cfg(test)]
#[path = "machine_workspaces_rpc_test.rs"]
mod tests;
