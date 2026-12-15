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

/// The most workspaces one machine may use at once. Central refuses a request
/// that would allow one more with `AllowanceLimitReached`, so one machine with
/// every allowance named as long as names go still fits a machine page.
pub const MAX_ACTIVE_ALLOWANCES_PER_MACHINE: usize = 512;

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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ListOrganizationMachines {
    pub operation_id: RequestId,
    #[serde(default)]
    pub after: Option<MachineId>,
    #[serde(default)]
    pub limit: PersonMachinePageLimit,
    #[serde(default)]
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationMachineStateFilter {
    Active,
    Revoked,
    #[default]
    All,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct OrganizationMachinePage {
    pub machines: Vec<OrganizationMachine>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        specta(type = Option<MachineId>)
    )]
    pub next: Option<MachineId>,
}

/// Room left in one link frame for the reply around a machine page: the
/// frame kind, correlation id, call name and organization target.
const MACHINE_PAGE_FRAME_HEADROOM_BYTES: usize = 4 * 1024;

/// The most bytes one encoded machine page may take, so its reply frame stays
/// within the link's egress limit.
pub const MACHINE_PAGE_BODY_BUDGET_BYTES: usize =
    crate::LINK_MAX_EGRESS_TEXT_BYTES - MACHINE_PAGE_FRAME_HEADROOM_BYTES;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MachinePageBudgetError {
    /// One machine encodes to more than a whole page may carry.
    #[error("machine {machine_id} alone encodes to {bytes} bytes, more than a page may carry")]
    MachineTooLarge { machine_id: MachineId, bytes: usize },
    /// The page could not be encoded, or not within the budget.
    #[error("a machine page could not be encoded within its budget")]
    Unencodable,
}

impl OrganizationMachinePage {
    /// The longest prefix of `fetched`, in order, whose encoded page fits
    /// `budget_bytes`. `more_fetched` says machines follow `fetched`. `next`
    /// names the last machine included whenever any machine is left for a
    /// later page, so paging always moves forward by at least one machine.
    pub fn fill_within(
        fetched: Vec<OrganizationMachine>,
        more_fetched: bool,
        budget_bytes: usize,
    ) -> Result<Self, MachinePageBudgetError> {
        // `{"machines":[` + `],"next":` + `}`, with `next` priced as a quoted
        // machine id whether or not it is set.
        const PAGE_FRAME_BYTES: usize = 13 + 9 + 1;
        let mut used = PAGE_FRAME_BYTES;
        let mut machines = Vec::with_capacity(fetched.len());
        let mut fetched = fetched.into_iter().peekable();
        while let Some(machine) = fetched.peek() {
            let machine_bytes = encoded_len(machine)?;
            let next_bytes = encoded_len(&machine.machine_id)?;
            let separator = usize::from(!machines.is_empty());
            let needed = machine_bytes + separator;
            if used + needed + next_bytes > budget_bytes {
                if machines.is_empty() {
                    return Err(MachinePageBudgetError::MachineTooLarge {
                        machine_id: machine.machine_id.clone(),
                        bytes: machine_bytes,
                    });
                }
                break;
            }
            used += needed;
            machines.extend(fetched.next());
        }
        let left = fetched.peek().is_some() || more_fetched;
        let next = if left {
            machines.last().map(|machine| machine.machine_id.clone())
        } else {
            None
        };
        let page = Self { machines, next };
        if encoded_len(&page)? > budget_bytes {
            return Err(MachinePageBudgetError::Unencodable);
        }
        Ok(page)
    }
}

fn encoded_len(value: &impl Serialize) -> Result<usize, MachinePageBudgetError> {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len())
        .map_err(|_| MachinePageBudgetError::Unencodable)
}

/// One machine that has completed at least one enrollment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationMachinePresence {
    Connected {
        connected_since_millis: UnixMillis,
    },
    Offline {
        #[serde(deserialize_with = "Option::deserialize")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            specta(type = Option<UnixMillis>)
        )]
        last_seen_at_millis: Option<UnixMillis>,
    },
    Unknown {},
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum SetMachineWorkspaceAllowanceResult {
    /// `workspaceId`, `state` and `updatedAtMillis` are the operation's
    /// receipt: a repeat of the same operation id answers them unchanged,
    /// whatever has happened to the pair since. `workspaceName` is live
    /// display metadata, read from the workspace directory when the answer is
    /// sent, so a repeat after a rename shows the new name.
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
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum SetMachineWorkspaceAllowanceRefusal {
    NotPermitted {},
    SecondFactorRequired {
        within_seconds: NonZeroU32,
    },
    MachineNotFound {},
    MachineRevoked {},
    WorkspaceNotFound {},
    WorkspaceNotActive {},
    Conflict {},
    /// The machine already uses `MAX_ACTIVE_ALLOWANCES_PER_MACHINE`
    /// workspaces. Withdraw one before allowing another.
    AllowanceLimitReached {},
}

#[cfg(test)]
#[path = "machine_management_test.rs"]
mod tests;

#[cfg(test)]
#[path = "machine_page_budget_test.rs"]
mod page_budget_tests;
