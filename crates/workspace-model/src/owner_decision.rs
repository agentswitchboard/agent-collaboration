use crate::{DeliverableId, ProjectId, TrailTag, TrailText, WorkLogEntryId, WorkspaceId};
use serde::{Deserialize, Serialize};

/// The immutable content of a Session's proposed owner decision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnerDecisionDraft {
    pub project_id: ProjectId,
    pub body: TrailText,
    pub tags: Vec<TrailTag>,
    pub supersedes: Option<WorkLogEntryId>,
    pub deliverable_id: Option<DeliverableId>,
}

/// Central reserves the eventual work-log key when it accepts the proposal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnerDecisionProposal {
    pub entry_id: WorkLogEntryId,
    pub workspace_id: WorkspaceId,
    pub draft: OwnerDecisionDraft,
}
