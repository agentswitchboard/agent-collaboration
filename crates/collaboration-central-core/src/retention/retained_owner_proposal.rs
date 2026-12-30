//! Decode a retained owner proposal, including a permanently erased body.
use central_storage::{ReadOutcome, StoreFailure};
use fleet_runtime_ports::{
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use workspace_ids::CentralSessionId;
use workspace_model::{
    WorkLogEntryId,
    owner_decision::{OwnerDecisionDraft, OwnerDecisionProposal},
};

pub(crate) struct RetainedProposal {
    pub(crate) proposal: OwnerDecisionProposal,
    pub(crate) text_deleted: bool,
}

// A stored draft can have an erased body. Incoming drafts still require
// nonempty TrailText and cannot manufacture a recorded decision.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredDraft {
    project_id: workspace_model::ProjectId,
    body: String,
    tags: Vec<workspace_model::TrailTag>,
    supersedes: Option<WorkLogEntryId>,
    deliverable_id: Option<workspace_model::DeliverableId>,
}

pub(super) fn decode_proposal(
    rows: &ReadOutcome,
) -> Result<Option<(CentralSessionId, RetainedProposal)>, StoreFailure> {
    let row = match rows.rows.as_slice() {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(corrupt("approval_owner_decision_proposals.uniqueness")),
    };
    let draft: StoredDraft = json(
        string(rows, row, "draft_json")?,
        "approval_owner_decision_proposals.draft_json",
    )?;
    let text_deleted = draft.body.is_empty();
    let body = if text_deleted {
        "[Text permanently deleted by workspace administrator]".to_owned()
    } else {
        draft.body
    }
    .try_into()
    .map_err(|_| corrupt("approval_owner_decision_proposals.draft_json.body"))?;
    Ok(Some((
        string(rows, row, "proposer_session_id")?
            .parse()
            .map_err(|_| corrupt("approval_owner_decision_proposals.proposer_session_id"))?,
        RetainedProposal {
            text_deleted,
            proposal: OwnerDecisionProposal {
                entry_id: string(rows, row, "entry_id")?
                    .parse()
                    .map_err(|_| corrupt("approval_owner_decision_proposals.entry_id"))?,
                workspace_id: string(rows, row, "workspace_id")?
                    .parse()
                    .map_err(|_| corrupt("approval_owner_decision_proposals.workspace_id"))?,
                draft: OwnerDecisionDraft {
                    project_id: draft.project_id,
                    body,
                    tags: draft.tags,
                    supersedes: draft.supersedes,
                    deliverable_id: draft.deliverable_id,
                },
            },
        },
    )))
}
