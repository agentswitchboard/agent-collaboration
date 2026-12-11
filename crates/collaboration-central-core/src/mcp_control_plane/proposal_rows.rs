//! `mcp_policy_proposals` (E8): a server-computed preview pinned to the
//! revision vector it was computed against; confirming it is a CAS on its
//! state, committed with the rules and history it writes.
use super::sql_columns::{
    StoredRow, decode_one, integer_value, json_value, optional_text_value, text_value, time_value,
};
use super::workspace_policy_rows::is_valid_rule;
use central_link_protocol::mcp_control_plane_rpc::{PolicyProposalView, ToolRuleChange};
use central_storage::{GuardedStatement, Statement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::PersonId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{McpPolicyProposalId, PolicyProposalState};

/// One proposed change Central may confirm: both sides name the change's own
/// tool, and each is a rule Central may store (`is_valid_rule`).
pub(super) fn is_valid_change(change: &ToolRuleChange) -> bool {
    change.after.tool_name == change.tool_name
        && is_valid_rule(&change.after)
        && change
            .before
            .as_ref()
            .is_none_or(|before| before.tool_name == change.tool_name && is_valid_rule(before))
}

fn decode_proposal(row: &StoredRow<'_>) -> Result<PolicyProposalView, StoreFailure> {
    let state = row.code("state", PolicyProposalState::from_stored)?;
    let decided = matches!(
        state,
        PolicyProposalState::Accepted | PolicyProposalState::Rejected
    );
    if decided != row.optional_text("decided_by_person_id")?.is_some()
        || (state != PolicyProposalState::Proposed) != row.optional_text("decided_at")?.is_some()
    {
        return Err(corrupt("mcp_policy_proposals.state"));
    }
    let changes: Vec<ToolRuleChange> = row.json("proposed_diff_json")?;
    if changes.is_empty() || !changes.iter().all(is_valid_change) {
        return Err(corrupt("mcp_policy_proposals.proposed_diff_json"));
    }
    Ok(PolicyProposalView {
        proposal_id: row.parsed("proposal_id")?,
        workspace_id: row.parsed("workspace_id")?,
        attachment_id: row.parsed("attachment_id")?,
        created_by_person_id: row.parsed("created_by_person_id")?,
        expected_policy_revision: row.counter("expected_policy_revision")?,
        expected_catalog_revision: row.counter("expected_catalog_revision")?,
        expected_attachment_revision: row.counter("expected_attachment_revision")?,
        changes,
        state,
        expires_at: row.time("expires_at")?,
    })
}

pub(crate) async fn read_proposal(
    host: &impl CentralStore,
    proposal: &McpPolicyProposalId,
) -> Result<Option<PolicyProposalView>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT proposal_id,workspace_id,attachment_id,created_by_person_id,expected_policy_revision,expected_catalog_revision,expected_attachment_revision,proposed_diff_json,state,decided_by_person_id,decided_at,expires_at,created_at,updated_at FROM mcp_policy_proposals WHERE proposal_id=?",
            args: vec![text_value(proposal)],
        })
        .await?;
    decode_one(&rows, "mcp_policy_proposals", decode_proposal)
}

pub(crate) fn plan_insert_proposal(
    proposal: &PolicyProposalView,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "INSERT INTO mcp_policy_proposals(proposal_id,workspace_id,attachment_id,created_by_person_id,expected_policy_revision,expected_catalog_revision,expected_attachment_revision,proposed_diff_json,state,decided_by_person_id,decided_at,expires_at,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,'proposed',NULL,NULL,?,?,?)",
        vec![
            text_value(&proposal.proposal_id),
            text_value(&proposal.workspace_id),
            text_value(&proposal.attachment_id),
            text_value(&proposal.created_by_person_id),
            integer_value(
                proposal.expected_policy_revision,
                "expected_policy_revision",
            )?,
            integer_value(
                proposal.expected_catalog_revision,
                "expected_catalog_revision",
            )?,
            integer_value(
                proposal.expected_attachment_revision,
                "expected_attachment_revision",
            )?,
            json_value(&proposal.changes, "mcp_policy_proposals.proposed_diff_json")?,
            time_value(proposal.expires_at),
            time_value(now),
            time_value(now),
        ],
    ))
}

/// End a still-proposed draft: accepted or rejected by `decider`, or
/// superseded or expired by Central.
pub(crate) fn plan_end_proposal(
    proposal: &McpPolicyProposalId,
    state: PolicyProposalState,
    decider: Option<&PersonId>,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "UPDATE mcp_policy_proposals SET state=?,decided_by_person_id=?,decided_at=?,updated_at=? WHERE proposal_id=? AND state='proposed'",
        vec![
            text_value(state.as_stored()),
            optional_text_value(decider),
            time_value(now),
            time_value(now),
            text_value(proposal),
        ],
    ))
}
