//! A person lists the organization's enrolled machines and sets which workspaces
//! each one may use, over their admitted person link.

use super::MachineAllowanceState;
use fleet_identity_protocol::{EnrollmentId, OrganizationId, UnixMillis};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::{NonZeroU32, NonZeroU64};
use workspace_ids::{MachineId, RequestId, WorkspaceId};
use workspace_model::ResourceName;

pub const PERSON_MACHINE_PAGE_LIMIT: u16 = 100;

pub struct ListOrganizationMachinesRpc;

impl IndependentReplyRpc for ListOrganizationMachinesRpc {}

impl Rpc for ListOrganizationMachinesRpc {
    type Target = OrganizationId;
    type Request = ListOrganizationMachines;
    type Reply = OrganizationMachinePage;
}

/// `after`, `limit` and `stateFilter` may be omitted; an omitted limit is 100
/// and an omitted filter lists every machine.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListOrganizationMachines {
    pub operation_id: RequestId,
    pub after: Option<MachineId>,
    pub limit: PersonMachinePageLimit,
    pub state_filter: OrganizationMachineStateFilter,
}

impl<'de> Deserialize<'de> for ListOrganizationMachines {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            operation_id: RequestId,
            #[serde(default)]
            after: Option<MachineId>,
            #[serde(default)]
            limit: PersonMachinePageLimit,
            #[serde(default)]
            state_filter: OrganizationMachineStateFilter,
        }
        let Fields {
            operation_id,
            after,
            limit,
            state_filter,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            operation_id,
            after,
            limit,
            state_filter,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u16", into = "u16")]
pub struct PersonMachinePageLimit(#[schemars(range(min = 1, max = PERSON_MACHINE_PAGE_LIMIT))] u16);

impl Default for PersonMachinePageLimit {
    fn default() -> Self {
        Self(PERSON_MACHINE_PAGE_LIMIT)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("machine page limit is outside 1..=100")]
pub struct InvalidPersonMachinePageLimit;

impl TryFrom<u16> for PersonMachinePageLimit {
    type Error = InvalidPersonMachinePageLimit;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        (1..=PERSON_MACHINE_PAGE_LIMIT)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidPersonMachinePageLimit)
    }
}

impl From<PersonMachinePageLimit> for u16 {
    fn from(limit: PersonMachinePageLimit) -> Self {
        limit.0
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OrganizationMachineStateFilter {
    Active,
    Revoked,
    #[default]
    All,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrganizationMachinePage {
    pub machines: Vec<OrganizationMachine>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub next: Option<MachineId>,
}

/// One machine that has completed at least one enrollment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrganizationMachine {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub enrollment_generation: NonZeroU64,
    pub label: String,
    pub state: OrganizationMachineState,
    pub presence: OrganizationMachinePresence,
    /// Only the workspaces the machine may use now.
    pub allowed_workspaces: Vec<OrganizationMachineWorkspaceAllowance>,
    pub created_at_millis: UnixMillis,
    pub updated_at_millis: UnixMillis,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OrganizationMachineState {
    Active,
    Revoked,
}

/// `Unknown` until the machine link reports run presence.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OrganizationMachinePresence {
    Connected {
        connected_since_millis: UnixMillis,
    },
    Offline {
        #[serde(deserialize_with = "Option::deserialize")]
        last_seen_at_millis: Option<UnixMillis>,
    },
    Unknown {},
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrganizationMachineWorkspaceAllowance {
    pub workspace_id: WorkspaceId,
    /// Omitted when the workspace has no directory row to name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<ResourceName>,
    pub state: MachineAllowanceState,
    pub updated_at_millis: UnixMillis,
}

pub struct SetMachineWorkspaceAllowanceRpc;

impl IndependentReplyRpc for SetMachineWorkspaceAllowanceRpc {}

impl Rpc for SetMachineWorkspaceAllowanceRpc {
    type Target = OrganizationId;
    type Request = SetMachineWorkspaceAllowance;
    type Reply = SetMachineWorkspaceAllowanceResult;
}

/// The UUIDv7 operation id makes a repeat of the same change answer the first
/// result without writing again.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetMachineWorkspaceAllowance {
    pub operation_id: RequestId,
    pub machine_id: MachineId,
    pub workspace_id: WorkspaceId,
    pub state: MachineAllowanceState,
}

impl<'de> Deserialize<'de> for SetMachineWorkspaceAllowance {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            operation_id: RequestId,
            machine_id: MachineId,
            workspace_id: WorkspaceId,
            state: MachineAllowanceState,
        }
        let Fields {
            operation_id,
            machine_id,
            workspace_id,
            state,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            operation_id,
            machine_id,
            workspace_id,
            state,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum SetMachineWorkspaceAllowanceResult {
    Applied {
        allowance: OrganizationMachineWorkspaceAllowance,
    },
    Refused {
        reason: SetMachineWorkspaceAllowanceRefusal,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SetMachineWorkspaceAllowanceRefusal {
    NotPermitted {},
    SecondFactorRequired { within_seconds: NonZeroU32 },
    MachineNotFound {},
    MachineRevoked {},
    WorkspaceNotFound {},
    WorkspaceNotActive {},
    Conflict {},
}

#[cfg(test)]
#[path = "machine_management_test.rs"]
mod tests;
