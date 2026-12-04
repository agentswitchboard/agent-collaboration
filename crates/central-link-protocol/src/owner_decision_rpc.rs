//! Person-link approval of a Session's immutable work-log proposal.
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Rpc;
use serde::{Deserialize, Serialize};
use workspace_ids::WorkLogEntryId;
use workspace_model::{RefusalReason, owner_decision::OwnerDecisionProposal};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OwnerDecisionRequest {
    Read { entry_id: WorkLogEntryId },
    Record { entry_id: WorkLogEntryId },
}

impl OwnerDecisionRequest {
    pub fn entry_id(&self) -> &WorkLogEntryId {
        match self {
            Self::Read { entry_id } | Self::Record { entry_id } => entry_id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OwnerDecisionReply {
    Pending { proposal: OwnerDecisionProposal },
    Recorded { entry_id: WorkLogEntryId },
    NotFound {},
    Conflict {},
    Refused { reason: RefusalReason },
}

pub struct RecordOwnerDecisionRpc;

impl Rpc for RecordOwnerDecisionRpc {
    type Target = OrganizationId;
    type Request = OwnerDecisionRequest;
    type Reply = OwnerDecisionReply;
}
